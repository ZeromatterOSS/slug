/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use allocative::Allocative;
use async_trait::async_trait;
use compact_str::CompactString;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;
use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisTargetIdentity;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::ConfiguredTargetValue;
use slug_build_api_v2::DefaultInfo;
use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::OutputGroupInfo;
use slug_build_api_v2::ProviderCollection;
use slug_build_api_v2::ProviderValue;
use slug_configuration_v2::HostPathFlavor;
use slug_events_v2::CaptureEvaluationEvents;
use slug_events_v2::EvaluationEvent;
use slug_events_v2::EventBatch;
use slug_events_v2::StarlarkSourceLocation;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::PackageIdentifier;
use slug_identity_v2::TargetName;
use slug_loading_v2::AttributeKind;
use slug_loading_v2::AttributeProvenance;
use slug_loading_v2::CoercedAttributeValue;
use slug_loading_v2::CommandRegistrationExpansionKey;
use slug_loading_v2::CommandRegistrationExpansionObservationKey;
use slug_loading_v2::HostPackageInventory;
use slug_loading_v2::HostPackageInventoryErrorRef;
use slug_loading_v2::HostPackageInventoryKey;
use slug_loading_v2::HostPackageInventoryObservationKey;
use slug_loading_v2::LoadedPackage;
use slug_loading_v2::LoadingPreparationNeeds;
use slug_loading_v2::LoadingPreparationOutcome;
use slug_loading_v2::ModuleRegistrationExpansion;
use slug_loading_v2::ModuleRegistrationExpansionKey;
use slug_loading_v2::ModuleRegistrationExpansionObservationError;
use slug_loading_v2::ModuleRegistrationExpansionObservationKey;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::attrs::AttributeDependencyConfiguration;
use slug_loading_v2::attrs::TransitionDefinition;
use slug_loading_v2::package::BuildSettingDeclaration;
use slug_loading_v2::package::NativeToolchainTarget;
use slug_loading_v2::package::StarlarkRuleImplementation;
use slug_loading_v2::package::ToolchainTypeRequirement;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
#[cfg(test)]
use slug_workspace_v2::PathObservationNamespace;
use starlark::PrintHandler;
use starlark::PrintLocation;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use crate::build_setting::matches_expected_text;
use crate::configured_analysis_cycle_detector::ConfiguredAnalysisCycleGuard;
use crate::configured_attribute::ConfiguredAttributeCondition;
use crate::configured_attribute::ConfiguredAttributeConditionKind;
use crate::configured_attribute::ResolvedRuleAttribute;
use crate::configured_attribute::resolve_configured_attribute;
use crate::configured_attribute::resolve_shared_configured_attribute;
use crate::configured_target::ConfiguredAttributeDependency;
use crate::exec_group::ConfiguredExecGroup;
use crate::execution_groups::ConfiguredExecGroupCollection;
use crate::execution_groups::ConfiguredExecGroupRow;
use crate::execution_groups::NormalizedExecGroupCollection;
use crate::execution_groups::NormalizedExecGroupRow;
use crate::execution_groups::normalize_execution_groups;
use crate::key::ConfigurationKey;
use crate::key::ConfigurationKind;
use crate::key::ConfiguredNodeKey;
use crate::key::ConfiguredTargetKey;
#[cfg(test)]
use crate::key::StarlarkOption;
use crate::result::ConfiguredActionAspectProvenance;
use crate::result::ConfiguredActionOwnerContext;
use crate::result::ConfiguredActionPlatformConstraint;
use crate::result::ConfiguredActionToolchainContext;
use crate::result::ConfiguredNodeKind;
use crate::result::ConfiguredNodeResult;
use crate::result::ConfiguredPlatform;
use crate::result::ConfiguredToolchainContextRow;
use crate::result::ConfiguredToolchainResolution;
use crate::result::ConfiguredToolchainResolutionRow;
use crate::result::ConfiguredToolchainSelection;
use crate::result::PlatformSemanticFact;
use crate::result::RunfilesPackageClosureRow;
use crate::result::RunfilesPackageCollector;
use crate::result::ToolchainTopology;
use crate::starlark_rule::LoadedRuleError;
use crate::starlark_rule::PreparedConfiguredAttribute;
use crate::starlark_rule::PreparedDependency;
use crate::starlark_rule::PreparedToolchain;
use crate::starlark_rule::evaluate_loaded_rule;
use crate::starlark_transition::PreparedTransitionSetting;
use crate::starlark_transition::evaluate as evaluate_starlark_transition;
use crate::subrule::ConfiguredDependencyDisposition;
use crate::subrule::ConfiguredDependencyValidation;
use crate::subrule::DeclaredDependencyKey;
use crate::subrule::configured_dependency_rows;
use crate::subrule::validate_configured_dependency;

mod execution_configuration;
mod source_file;
#[cfg(feature = "native-probe-observer")]
mod toolchain_resolution_probe;
use execution_configuration::execution_configuration;
pub use source_file::ObservedCatalogSourceFile;
pub use source_file::ObservedSourcePath;
pub use source_file::resolve_catalog_source_input_observed;
pub use source_file::resolve_source_input_observed;
#[cfg(feature = "native-probe-observer")]
pub use toolchain_resolution_probe::TOOLCHAIN_RESOLUTION_PROBE_LABELS;
#[cfg(feature = "native-probe-observer")]
pub use toolchain_resolution_probe::ToolchainResolutionProbeSnapshot;
#[cfg(feature = "native-probe-observer")]
pub use toolchain_resolution_probe::toolchain_resolution_probe_snapshot;

mod registration_error;
pub use registration_error::RegistrationAnalysisError;
#[cfg(test)]
#[path = "dice/registration_error_tests.rs"]
mod registration_error_tests;

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub enum AnalysisErrorKind {
    TargetNotFound {
        label: CanonicalLabel,
        build_file: PathBuf,
    },
    ExecutableRuleMissingExecutable {
        rule_class: CompactString,
    },
    StarlarkFail {
        message: String,
        prefix: EventBatch,
    },
    Message(String),
    Registration(RegistrationAnalysisError),
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct AnalysisError {
    kind: AnalysisErrorKind,
}

impl AnalysisError {
    pub fn message(message: impl Into<String>) -> Self {
        Self {
            kind: AnalysisErrorKind::Message(message.into()),
        }
    }

    fn new(message: impl Into<String>) -> Self {
        Self::message(message)
    }

    fn target_not_found(label: CanonicalLabel, build_file: PathBuf) -> Self {
        Self {
            kind: AnalysisErrorKind::TargetNotFound { label, build_file },
        }
    }

    fn from_loaded_rule_error(error: LoadedRuleError, events: Option<&EventBatch>) -> Self {
        let kind = match error {
            LoadedRuleError::Message(message) => AnalysisErrorKind::Message(message),
            // The failed node is transient. Share its local batch with the
            // terminal failure while keeping it available to the activation.
            LoadedRuleError::StarlarkFail(message) => AnalysisErrorKind::StarlarkFail {
                message,
                prefix: events.map(Dupe::dupe).unwrap_or_else(EventBatch::empty),
            },
            LoadedRuleError::ExecutableRuleMissingExecutable { rule_class } => {
                AnalysisErrorKind::ExecutableRuleMissingExecutable { rule_class }
            }
        };
        Self { kind }
    }

    pub fn kind(&self) -> &AnalysisErrorKind {
        &self.kind
    }
}

impl fmt::Display for AnalysisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            AnalysisErrorKind::TargetNotFound { label, build_file } => {
                write!(
                    f,
                    "target `{label}` was not found in {}",
                    build_file.display()
                )
            }
            AnalysisErrorKind::ExecutableRuleMissingExecutable { rule_class } => write!(
                f,
                "The rule '{rule_class}' is executable. It needs to create an executable File and pass it as the 'executable' parameter to the DefaultInfo it returns."
            ),
            AnalysisErrorKind::Message(message)
            | AnalysisErrorKind::StarlarkFail { message, .. } => f.write_str(message),
            AnalysisErrorKind::Registration(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AnalysisError {}

/// The single Need-aware production DICE identity for configured-target analysis.
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct ConfiguredNodeAnalysisKey {
    workspace: NormalizedAbsolutePath,
    node: ConfiguredNodeKey,
}

#[doc(hidden)]
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct ConfiguredNodeAnalysisObservationKey(ConfiguredNodeAnalysisKey);

/// The sole configured selector-condition match owner. Owner eligibility for
/// direct constraint values participates in DICE identity.
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct ConfiguredConditionKey {
    workspace: NormalizedAbsolutePath,
    target: ConfiguredTargetKey,
    allow_direct_constraint_value: bool,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct ConfiguredPlatformKey(NormalizedAbsolutePath, ConfiguredTargetKey);

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct ConfiguredTargetPlatformKey(NormalizedAbsolutePath, ConfigurationKey);

/// Provider-free, structural identity for configured toolchain selection.
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct ConfiguredToolchainResolutionKey {
    workspace: NormalizedAbsolutePath,
    configuration: ConfigurationKey,
    requirements: Arc<[ToolchainTypeRequirement]>,
    exec_compatible_with: Arc<[CanonicalLabel]>,
    toolchain_execution_platform: Option<Arc<CanonicalLabel>>,
}

#[doc(hidden)]
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct ConfiguredToolchainResolutionObservationKey(ConfiguredToolchainResolutionKey);

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
pub enum ConfiguredConditionMatch {
    Match,
    NoMatch,
}

pub type ConfiguredConditionOutcome = LoadingPreparationOutcome<
    Result<Arc<Result<ConfiguredConditionMatch, AnalysisError>>, ObservedPathFrontierError>,
>;

pub type ConfiguredPlatformOutcome = LoadingPreparationOutcome<
    Result<Arc<Result<Arc<ConfiguredPlatform>, AnalysisError>>, ObservedPathFrontierError>,
>;

pub type ConfiguredToolchainResolutionOutcome =
    LoadingPreparationOutcome<Arc<Result<Arc<ConfiguredToolchainResolution>, AnalysisError>>>;
#[doc(hidden)]
pub type ObservedConfiguredToolchainResolutionOutcome =
    AnalysisDriverOutcome<Arc<Result<Arc<ConfiguredToolchainResolution>, AnalysisError>>>;

impl ConfiguredConditionKey {
    pub fn new(
        workspace: NormalizedAbsolutePath,
        target: ConfiguredTargetKey,
    ) -> Result<Self, AnalysisError> {
        if target.configuration().slug_configuration().is_none() {
            return Err(AnalysisError::message(
                "configured-condition matching requires a structural Slug configuration",
            ));
        }
        Ok(Self {
            workspace,
            target,
            allow_direct_constraint_value: false,
        })
    }

    // Callers with an admitted target-platform context share condition truth.
    // Ordinary Starlark rules enable toolchain resolution by default; build
    // settings disable it (Bazel 9.2 RuleClass.Builder).
    fn for_platform_selector(
        workspace: NormalizedAbsolutePath,
        target: ConfiguredTargetKey,
    ) -> Result<Self, AnalysisError> {
        let mut key = Self::new(workspace, target)?;
        key.allow_direct_constraint_value = true;
        Ok(key)
    }

    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }

    pub fn target(&self) -> &ConfiguredTargetKey {
        &self.target
    }
}

impl ConfiguredPlatformKey {
    pub fn new(
        workspace: NormalizedAbsolutePath,
        target: ConfiguredTargetKey,
    ) -> Result<Self, AnalysisError> {
        if target.configuration().slug_configuration().is_none() {
            return Err(AnalysisError::message(
                "configured-platform analysis requires a structural Slug configuration",
            ));
        }
        Ok(Self(workspace, target))
    }
}

impl ConfiguredTargetPlatformKey {
    pub fn new(
        workspace: NormalizedAbsolutePath,
        configuration: ConfigurationKey,
    ) -> Result<Self, AnalysisError> {
        if configuration.slug_configuration().is_none() {
            return Err(AnalysisError::message(
                "target-platform analysis requires a structural Slug configuration",
            ));
        }
        Ok(Self(workspace, configuration))
    }
}

impl ConfiguredToolchainResolutionKey {
    pub fn new(
        workspace: NormalizedAbsolutePath,
        configuration: ConfigurationKey,
        requirements: Arc<[ToolchainTypeRequirement]>,
    ) -> Result<Self, AnalysisError> {
        if !matches!(
            configuration.kind(),
            ConfigurationKind::Target | ConfigurationKind::Exec
        ) || configuration.slug_configuration().is_none()
        {
            return Err(AnalysisError::message(
                "configured toolchain resolution requires a structural analysis configuration",
            ));
        }
        Ok(Self {
            workspace,
            configuration,
            requirements,
            exec_compatible_with: Arc::from([]),
            toolchain_execution_platform: None,
        })
    }

    pub fn with_exec_compatible_with(
        mut self,
        exec_compatible_with: Arc<[CanonicalLabel]>,
    ) -> Self {
        let mut constraints = exec_compatible_with.to_vec();
        constraints.sort_unstable();
        constraints.dedup();
        self.exec_compatible_with = constraints.into();
        self
    }

    pub fn with_toolchain_execution_platform(
        mut self,
        toolchain_execution_platform: Arc<CanonicalLabel>,
    ) -> Self {
        self.toolchain_execution_platform = Some(toolchain_execution_platform);
        self
    }

    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }

    pub fn configuration(&self) -> &ConfigurationKey {
        &self.configuration
    }

    pub fn requirements(&self) -> &[ToolchainTypeRequirement] {
        &self.requirements
    }

    pub fn exec_compatible_with(&self) -> &[CanonicalLabel] {
        &self.exec_compatible_with
    }

    pub fn toolchain_execution_platform(&self) -> Option<&Arc<CanonicalLabel>> {
        self.toolchain_execution_platform.as_ref()
    }
}

impl ConfiguredToolchainResolutionObservationKey {
    #[doc(hidden)]
    pub fn new(
        workspace: NormalizedAbsolutePath,
        configuration: ConfigurationKey,
        requirements: Arc<[ToolchainTypeRequirement]>,
    ) -> Result<Self, AnalysisError> {
        ConfiguredToolchainResolutionKey::new(workspace, configuration, requirements).map(Self)
    }

    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        self.0.workspace()
    }

    pub fn with_toolchain_execution_platform(
        mut self,
        toolchain_execution_platform: Arc<CanonicalLabel>,
    ) -> Self {
        self.0 = self
            .0
            .with_toolchain_execution_platform(toolchain_execution_platform);
        self
    }

    pub fn with_exec_compatible_with(
        mut self,
        exec_compatible_with: Arc<[CanonicalLabel]>,
    ) -> Self {
        self.0 = self.0.with_exec_compatible_with(exec_compatible_with);
        self
    }

    pub fn configuration(&self) -> &ConfigurationKey {
        self.0.configuration()
    }

    pub fn requirements(&self) -> &[ToolchainTypeRequirement] {
        self.0.requirements()
    }

    pub fn exec_compatible_with(&self) -> &[CanonicalLabel] {
        self.0.exec_compatible_with()
    }

    pub fn toolchain_execution_platform(&self) -> Option<&Arc<CanonicalLabel>> {
        self.0.toolchain_execution_platform()
    }
}

impl ConfiguredNodeAnalysisObservationKey {
    #[doc(hidden)]
    pub fn new(
        workspace: NormalizedAbsolutePath,
        node: impl Into<ConfiguredNodeKey>,
    ) -> Result<Self, AnalysisError> {
        ConfiguredNodeAnalysisKey::new(workspace, node).map(Self)
    }

    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        self.0.workspace()
    }

    pub fn node(&self) -> &ConfiguredNodeKey {
        self.0.node()
    }

    pub fn configured_target(&self) -> Option<&ConfiguredTargetKey> {
        self.0.configured_target()
    }
}

#[derive(Clone, Copy)]
enum ConfiguredAnalysisMode {
    Legacy,
    Observed,
}

type AnalysisDriverOutcome<T> = LoadingPreparationOutcome<Result<T, ObservedPathFrontierError>>;
type AnalysisSemanticOutcome<T> = AnalysisDriverOutcome<Result<T, AnalysisError>>;

macro_rules! analysis_value {
    ($outcome:expr) => {
        match $outcome {
            LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
        }
    };
}

#[doc(hidden)]
pub type ObservedConfiguredNodeAnalysisPreparationOutcome =
    AnalysisSemanticOutcome<ConfiguredNodeAnalysisObservationKey>;

impl ConfiguredNodeAnalysisKey {
    pub fn new(
        workspace: NormalizedAbsolutePath,
        node: impl Into<ConfiguredNodeKey>,
    ) -> Result<Self, AnalysisError> {
        let node = node.into();
        if let Some(target) = node.configured_target() {
            let configuration = target.configuration();
            let Some(structural) = configuration.slug_configuration() else {
                return Err(AnalysisError::message(
                    "production configured-node analysis requires a structural Slug configuration",
                ));
            };
            if configuration.kind() == ConfigurationKind::NoConfig
                && (structural != &slug_configuration_v2::SlugConfiguration::no_config()
                    || target.toolchain_execution_platform().is_some()
                    || !target.should_apply_rule_transition())
            {
                return Err(AnalysisError::message("noncanonical NoConfig analysis key"));
            }
        }
        Ok(Self { workspace, node })
    }

    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }

    pub fn node(&self) -> &ConfiguredNodeKey {
        &self.node
    }

    pub fn configured_target(&self) -> Option<&ConfiguredTargetKey> {
        self.node.configured_target()
    }
}

#[async_trait]
impl Key for ConfiguredConditionKey {
    type Value = ConfiguredConditionOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let guard = ctx.cycle_guard::<ConfiguredAnalysisCycleGuard>();
        let future = compute_configured_condition(ctx, self);
        let result = match guard {
            Ok(Some(guard)) => match guard.guard_this(future).await {
                Ok(value) => value,
                Err(error) => {
                    analysis_semantic_complete(Err(AnalysisError::message(error.to_string())))
                }
            },
            Ok(None) => future.await,
            Err(error) => {
                analysis_semantic_complete(Err(AnalysisError::message(error.to_string())))
            }
        };
        match result {
            LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                LoadingPreparationOutcome::Complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(result)) => {
                LoadingPreparationOutcome::Complete(Ok(Arc::new(result)))
            }
        }
    }

    fn equality(left: &Self::Value, right: &Self::Value) -> bool {
        matches!(
            (left, right),
            (
                LoadingPreparationOutcome::Complete(Ok(left)),
                LoadingPreparationOutcome::Complete(Ok(right)),
            ) if matches!((left.as_ref(), right.as_ref()), (Ok(left), Ok(right)) if left == right)
        )
    }

    fn validity(value: &Self::Value) -> bool {
        matches!(
            value,
            LoadingPreparationOutcome::Complete(Ok(result)) if result.as_ref().is_ok()
        )
    }
}

fn configured_platform_equality(
    left: &ConfiguredPlatformOutcome,
    right: &ConfiguredPlatformOutcome,
) -> bool {
    matches!(
        (left, right),
        (
            LoadingPreparationOutcome::Complete(Ok(left)),
            LoadingPreparationOutcome::Complete(Ok(right)),
        ) if matches!((left.as_ref(), right.as_ref()), (Ok(left), Ok(right)) if left == right)
    )
}

fn configured_platform_validity(value: &ConfiguredPlatformOutcome) -> bool {
    matches!(
        value,
        LoadingPreparationOutcome::Complete(Ok(result)) if result.as_ref().is_ok()
    )
}

#[async_trait]
impl Key for ConfiguredPlatformKey {
    type Value = ConfiguredPlatformOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        match compute_configured_platform(ctx, self).await {
            LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                LoadingPreparationOutcome::Complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(result)) => {
                LoadingPreparationOutcome::Complete(Ok(Arc::new(result)))
            }
        }
    }

    fn equality(left: &Self::Value, right: &Self::Value) -> bool {
        configured_platform_equality(left, right)
    }

    fn validity(value: &Self::Value) -> bool {
        configured_platform_validity(value)
    }
}

#[async_trait]
impl Key for ConfiguredTargetPlatformKey {
    type Value = ConfiguredPlatformOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let structural = self
            .1
            .slug_configuration()
            .expect("ConfiguredTargetPlatformKey validates structural configuration");
        let label = match structural.target_platform_label() {
            Ok(label) => label,
            Err(error) => {
                return LoadingPreparationOutcome::Complete(Ok(Arc::new(Err(
                    AnalysisError::message(error.to_string()),
                ))));
            }
        };
        let key = ConfiguredPlatformKey::new(
            self.0.dupe(),
            ConfiguredTargetKey::new(label, self.1.clone()),
        )
        .expect("target platform inherits structural configuration");
        match ctx.compute(&key).await {
            Ok(value) => value,
            Err(error) => LoadingPreparationOutcome::Complete(Ok(Arc::new(Err(
                AnalysisError::message(format!("computing target platform through DICE: {error}")),
            )))),
        }
    }

    fn equality(left: &Self::Value, right: &Self::Value) -> bool {
        configured_platform_equality(left, right)
    }

    fn validity(value: &Self::Value) -> bool {
        configured_platform_validity(value)
    }
}

fn analysis_semantic_complete<T>(result: Result<T, AnalysisError>) -> AnalysisSemanticOutcome<T> {
    LoadingPreparationOutcome::Complete(Ok(result))
}

fn package_inventory_error(error: HostPackageInventoryErrorRef<'_>) -> AnalysisError {
    let message = match error {
        HostPackageInventoryErrorRef::Root(error) => error.to_string(),
        HostPackageInventoryErrorRef::CanonicalRoute(error) => error.to_string(),
        HostPackageInventoryErrorRef::Canonical(error) => error.to_string(),
    };
    AnalysisError::message(message)
}

async fn compute_configured_package_input(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: NormalizedAbsolutePath,
    package: PackageIdentifier,
    context: &str,
) -> AnalysisSemanticOutcome<ConfiguredPackageValue> {
    match mode {
        ConfiguredAnalysisMode::Legacy => {
            match ctx
                .compute(&HostPackageInventoryKey::new(workspace, package))
                .await
            {
                Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
                Ok(LoadingPreparationOutcome::Complete(value)) => {
                    analysis_semantic_complete(Ok(value))
                }
                Err(error) => analysis_semantic_complete(Err(AnalysisError::message(format!(
                    "{context}: {error}"
                )))),
            }
        }
        ConfiguredAnalysisMode::Observed => {
            match HostPackageInventoryObservationKey::new(workspace, package)
                .compute_semantic(ctx)
                .await
            {
                Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
                Ok(LoadingPreparationOutcome::Complete(Err(
                    slug_loading_v2::HostPackageInventoryObservationError::Frontier(error),
                ))) => LoadingPreparationOutcome::Complete(Err(error)),
                Ok(LoadingPreparationOutcome::Complete(Err(
                    slug_loading_v2::HostPackageInventoryObservationError::CanonicalRoute(error),
                ))) => {
                    analysis_semantic_complete(Err(AnalysisError::message(format!("{error:?}"))))
                }
                Ok(LoadingPreparationOutcome::Complete(Ok(inventory))) => {
                    analysis_semantic_complete(Ok(inventory))
                }
                Err(error) => analysis_semantic_complete(Err(AnalysisError::message(format!(
                    "{context}: {error}"
                )))),
            }
        }
    }
}

/// Resolve the root setting and structural configuration before admitting the
/// sole configured-analysis DICE key.
pub async fn prepare_configured_node_analysis(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    requested: CanonicalLabel,
    configuration: ConfigurationKey,
) -> LoadingPreparationOutcome<Result<ConfiguredNodeAnalysisKey, AnalysisError>> {
    match prepare_configured_node_analysis_driver(
        ctx,
        ConfiguredAnalysisMode::Legacy,
        workspace,
        requested,
        configuration,
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
        LoadingPreparationOutcome::Complete(Ok(result)) => {
            LoadingPreparationOutcome::Complete(result)
        }
        LoadingPreparationOutcome::Complete(Err(error)) => {
            panic!("legacy configured-analysis preparation produced frontier error: {error}")
        }
    }
}

#[doc(hidden)]
pub async fn prepare_configured_node_analysis_observed(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    requested: CanonicalLabel,
    configuration: ConfigurationKey,
) -> ObservedConfiguredNodeAnalysisPreparationOutcome {
    prepare_configured_node_analysis_driver(
        ctx,
        ConfiguredAnalysisMode::Observed,
        workspace,
        requested,
        configuration,
    )
    .await
    .map(|result| result.map(|result| result.map(ConfiguredNodeAnalysisObservationKey)))
}

async fn prepare_configured_node_analysis_driver(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: NormalizedAbsolutePath,
    requested: CanonicalLabel,
    configuration: ConfigurationKey,
) -> AnalysisSemanticOutcome<ConfiguredNodeAnalysisKey> {
    prepare_configured_node_analysis_driver_with_source_admission(
        ctx,
        mode,
        workspace,
        requested,
        configuration,
        false,
    )
    .await
}

const CONFIGURED_TARGET_PACKAGE_CONTEXT: &str = "loading configured target package through DICE";
const STRUCTURAL_NODE_CONFIGURATION_REQUIRED: &str =
    "production configured-node analysis requires a structural Slug configuration";

macro_rules! semantic_value {
    ($outcome:expr) => {
        match $outcome {
            LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
        }
    };
}

async fn prepare_configured_node_analysis_driver_with_source_admission(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: NormalizedAbsolutePath,
    requested: CanonicalLabel,
    configuration: ConfigurationKey,
    source_admitted: bool,
) -> AnalysisSemanticOutcome<ConfiguredNodeAnalysisKey> {
    if configuration.slug_configuration().is_none() {
        return analysis_semantic_complete(Err(AnalysisError::message(
            STRUCTURAL_NODE_CONFIGURATION_REQUIRED,
        )));
    }
    let package = compute_configured_package_input(
        ctx,
        mode,
        workspace.dupe(),
        requested.package().clone(),
        CONFIGURED_TARGET_PACKAGE_CONTEXT,
    )
    .await;
    let inventory = semantic_value!(package);
    analysis_semantic_complete(prepare_configured_node_in_inventory(
        workspace,
        requested,
        configuration,
        source_admitted,
        &inventory,
    ))
}

fn prepare_configured_node_in_inventory(
    workspace: NormalizedAbsolutePath,
    requested: CanonicalLabel,
    configuration: ConfigurationKey,
    source_admitted: bool,
    inventory: &HostPackageInventory,
) -> Result<ConfiguredNodeAnalysisKey, AnalysisError> {
    let node = if inventory_admits_null_node(&requested, source_admitted, inventory)? {
        ConfiguredNodeKey::null(requested)
    } else {
        ConfiguredNodeKey::configured(ConfiguredTargetKey::new(requested, configuration))
    };
    ConfiguredNodeAnalysisKey::new(workspace, node)
}

fn inventory_admits_null_node(
    requested: &CanonicalLabel,
    source_admitted: bool,
    inventory: &HostPackageInventory,
) -> Result<bool, AnalysisError> {
    let package = inventory.loaded().map_err(package_inventory_error)?;
    let target = package
        .targets
        .iter()
        .find(|target| target.name == requested.target().as_str());
    match target {
        Some(target) => Ok(matches!(
            target.kind,
            PackageTargetKind::ExportedFile | PackageTargetKind::PackageGroup { .. }
        )),
        None if source_admitted => Ok(true),
        None => Err(AnalysisError::target_not_found(
            requested.clone(),
            package.build_file.clone(),
        )),
    }
}

async fn build_setting_declaration(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    setting: &CanonicalLabel,
) -> AnalysisSemanticOutcome<BuildSettingDeclaration> {
    let (terminal, declaration) =
        semantic_value!(label_flag::declaration(ctx, mode, workspace, setting).await);
    if &terminal != setting {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "build-setting aliases in transitions are unsupported",
        )));
    }
    analysis_semantic_complete(Ok(declaration))
}

/// Keep this walk separate from configured-node analysis: a condition alias
/// must reject a selected non-setting without analyzing that arbitrary rule.
/// The caller directly observes every visited package, including when two
/// selected leaves have the same condition truth.
fn resolve_configured_condition_target<'a>(
    ctx: &'a mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &'a NormalizedAbsolutePath,
    configuration: &'a ConfigurationKey,
    requested: &'a CanonicalLabel,
    allow_direct_constraint_value: bool,
) -> Pin<
    Box<
        dyn Future<Output = AnalysisSemanticOutcome<(CanonicalLabel, ConfiguredPackageValue)>>
            + Send
            + 'a,
    >,
> {
    Box::pin(async move {
        let mut visited = SmallSet::new();
        let mut label = requested.clone();
        loop {
            if !visited.insert(label.clone()) {
                return analysis_semantic_complete(Err(AnalysisError::message(format!(
                    "configured condition alias cycle at {label}"
                ))));
            }
            let inventory = semantic_value!(
                compute_configured_package_input(
                    ctx,
                    mode,
                    workspace.dupe(),
                    label.package().clone(),
                    "loading configured condition target package through DICE",
                )
                .await
            );
            let package = match inventory.loaded() {
                Ok(package) => package,
                Err(error) => {
                    return analysis_semantic_complete(Err(package_inventory_error(error)));
                }
            };
            let Some(target) = package
                .targets
                .iter()
                .find(|target| target.name == label.target().as_str())
            else {
                return analysis_semantic_complete(Err(AnalysisError::target_not_found(
                    label,
                    package.build_file.clone(),
                )));
            };
            match &target.kind {
                PackageTargetKind::ConfigSetting { .. } => {
                    return analysis_semantic_complete(Ok((label, inventory)));
                }
                PackageTargetKind::NativeToolchain(NativeToolchainTarget::ConstraintValue {
                    ..
                }) if allow_direct_constraint_value => {
                    return analysis_semantic_complete(Ok((label, inventory)));
                }
                PackageTargetKind::NativeToolchain(NativeToolchainTarget::ConstraintValue {
                    ..
                }) => {
                    return analysis_semantic_complete(Err(AnalysisError::message(format!(
                        "target {requested} is not a valid select() condition for this owner"
                    ))));
                }
                PackageTargetKind::Alias { actual } => {
                    let actual = match actual {
                        slug_loading_v2::package::AliasActual::Visible(actual) => actual,
                        slug_loading_v2::package::AliasActual::NonVisible(actual) => {
                            return analysis_semantic_complete(Err(AnalysisError::message(
                                format!("native alias actual repository is not visible: {actual}"),
                            )));
                        }
                    };
                    let selector_labels = actual
                        .selector_key_labels()
                        .into_iter()
                        .collect::<SmallSet<_>>()
                        .into_iter()
                        .collect();
                    let conditions = semantic_value!(
                        prepare_configured_attribute_conditions(
                            ctx,
                            mode,
                            workspace,
                            configuration,
                            selector_labels,
                            true,
                        )
                        .await
                    );
                    label = match resolve_configured_attribute(actual, &conditions.values) {
                        Ok(CoercedAttributeValue::Label(selected)) => {
                            Arc::unwrap_or_clone(selected)
                        }
                        Ok(_) => {
                            return analysis_semantic_complete(Err(AnalysisError::message(
                                "native alias actual must resolve to a label",
                            )));
                        }
                        Err(error) => {
                            return analysis_semantic_complete(Err(AnalysisError::message(
                                format!("resolving native alias actual: {error}"),
                            )));
                        }
                    };
                }
                _ => {
                    return analysis_semantic_complete(Err(AnalysisError::message(format!(
                        "target {requested} is not a config_setting"
                    ))));
                }
            }
        }
    })
}

async fn compute_configured_condition(
    ctx: &mut DiceComputations<'_>,
    key: &ConfiguredConditionKey,
) -> AnalysisSemanticOutcome<ConfiguredConditionMatch> {
    let (selected, package_inventory) = semantic_value!(
        resolve_configured_condition_target(
            ctx,
            ConfiguredAnalysisMode::Observed,
            &key.workspace,
            key.target.configuration(),
            key.target.label(),
            key.allow_direct_constraint_value,
        )
        .await
    );
    let package = match package_inventory.loaded() {
        Ok(package) => package,
        Err(error) => return analysis_semantic_complete(Err(package_inventory_error(error))),
    };
    let Some(target) = package
        .targets
        .iter()
        .find(|target| target.name == selected.target().as_str())
    else {
        return analysis_semantic_complete(Err(AnalysisError::target_not_found(
            selected.clone(),
            package.build_file.clone(),
        )));
    };
    if matches!(
        &target.kind,
        PackageTargetKind::NativeToolchain(NativeToolchainTarget::ConstraintValue { .. })
    ) {
        let requested = ConfiguredTargetKey::new(selected, key.target.configuration().clone());
        let constraint = semantic_value!(
            compute_configured_constraint(
                ctx,
                &key.workspace,
                &requested,
                key.target.configuration()
            )
            .await
        );
        let platform_key = ConfiguredTargetPlatformKey::new(
            key.workspace.dupe(),
            key.target.configuration().clone(),
        )
        .expect("configured condition has structural configuration");
        let platform = match ctx.compute(&platform_key).await {
            Ok(LoadingPreparationOutcome::Need(need)) => {
                return LoadingPreparationOutcome::Need(need);
            }
            Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            Ok(LoadingPreparationOutcome::Complete(Ok(value))) => match value.as_ref() {
                Ok(platform) => platform.dupe(),
                Err(error) => return analysis_semantic_complete(Err(error.clone())),
            },
            Err(error) => {
                return analysis_semantic_complete(Err(AnalysisError::message(format!(
                    "computing target platform for {}: {error}",
                    key.target.label()
                ))));
            }
        };
        return analysis_semantic_complete(Ok(
            if platform_has_actual_constraint(&platform, &constraint) {
                ConfiguredConditionMatch::Match
            } else {
                ConfiguredConditionMatch::NoMatch
            },
        ));
    }
    let PackageTargetKind::ConfigSetting { declaration } = &target.kind else {
        return analysis_semantic_complete(Err(AnalysisError::message(format!(
            "target {} is not a config_setting",
            key.target.label()
        ))));
    };
    let declaration = declaration.clone();
    if declaration.values().value().is_empty()
        && declaration.define_values().value().is_empty()
        && declaration.flag_values().value().is_empty()
        && declaration.constraint_values().value().is_empty()
    {
        return analysis_semantic_complete(Err(AnalysisError::message(format!(
            "config_setting {} must specify at least one non-empty predicate",
            key.target.label()
        ))));
    }
    let configuration = key
        .target
        .configuration()
        .slug_configuration()
        .expect("ConfiguredConditionKey validates structural configuration");
    let (native_match, mut first_error) = match configuration.matches_config_setting(
        declaration.values().value(),
        declaration.define_values().value(),
    ) {
        Ok(matches) => (matches, None),
        Err(error) => (
            false,
            Some(AnalysisError::message(format!(
                "matching native predicates for {}: {error}",
                key.target.label()
            ))),
        ),
    };

    let flags = label_flag::predicates(
        ctx,
        ConfiguredAnalysisMode::Observed,
        &key.workspace,
        key.target.configuration(),
        package,
        &declaration,
    )
    .await;
    let mut flag_match = false;
    let mut all_need: Option<LoadingPreparationNeeds> = None;
    let mut first_outer = None;
    match flags {
        LoadingPreparationOutcome::Need(need) => all_need = Some(need),
        LoadingPreparationOutcome::Complete(Err(error)) => first_outer = Some(error),
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            first_error.get_or_insert(error);
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(flags))) => flag_match = flags.matches,
    }
    let mut constraint_match = true;
    if !declaration.constraint_values().value().is_empty() {
        let platform_key = ConfiguredTargetPlatformKey::new(
            key.workspace.dupe(),
            key.target.configuration().clone(),
        )
        .expect("configured condition has structural configuration");
        let platform = match ctx.compute(&platform_key).await {
            Ok(LoadingPreparationOutcome::Need(need)) => {
                all_need = Some(all_need.map_or(need.clone(), |current| {
                    current
                        .try_union(&need)
                        .expect("configured-condition Needs agree")
                }));
                None
            }
            Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
                if first_outer.is_none() {
                    first_outer = Some(error);
                }
                None
            }
            Ok(LoadingPreparationOutcome::Complete(Ok(result))) => match result.as_ref() {
                Ok(platform) => Some(platform.dupe()),
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error.clone());
                    }
                    None
                }
            },
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(AnalysisError::message(format!(
                        "computing target platform for {}: {error}",
                        key.target.label()
                    )));
                }
                None
            }
        };
        for requested in declaration.constraint_values().value().iter() {
            let requested =
                ConfiguredTargetKey::new(requested.clone(), key.target.configuration().clone());
            match compute_configured_constraint(
                ctx,
                &key.workspace,
                &requested,
                key.target.configuration(),
            )
            .await
            {
                LoadingPreparationOutcome::Need(need) => {
                    all_need = Some(all_need.map_or(need.clone(), |current| {
                        current
                            .try_union(&need)
                            .expect("configured-condition Needs agree")
                    }));
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    if first_outer.is_none() {
                        first_outer = Some(error);
                    }
                }
                LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
                LoadingPreparationOutcome::Complete(Ok(Ok(constraint))) => {
                    constraint_match &= platform.as_ref().is_some_and(|platform| {
                        platform_has_actual_constraint(platform, &constraint)
                    });
                }
            }
        }
    }
    if let Some(error) = first_outer {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(need) = all_need {
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = first_error {
        return analysis_semantic_complete(Err(error));
    }
    analysis_semantic_complete(Ok(if native_match && flag_match && constraint_match {
        ConfiguredConditionMatch::Match
    } else {
        ConfiguredConditionMatch::NoMatch
    }))
}

impl fmt::Display for ConfiguredNodeAnalysisKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "configured-node-analysis:{}", self.node)
    }
}

impl fmt::Display for ConfiguredNodeAnalysisObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

impl fmt::Display for ConfiguredConditionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "configured-condition:{}", self.target)
    }
}

impl fmt::Display for ConfiguredPlatformKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "configured-platform:{}", self.1)
    }
}

impl fmt::Display for ConfiguredTargetPlatformKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "configured-target-platform:{}", self.1)
    }
}

type RootAnalysisKeyValue =
    LoadingPreparationOutcome<Arc<Result<Arc<ConfiguredNodeResult>, AnalysisError>>>;
type RootAnalysisDriverValue =
    AnalysisDriverOutcome<Arc<Result<Arc<ConfiguredNodeResult>, AnalysisError>>>;

macro_rules! root_value {
    ($outcome:expr) => {
        match $outcome {
            LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(value)) => match value.as_ref() {
                Ok(result) => result.dupe(),
                Err(error) => return root_analysis_driver_complete(Err(error.clone())),
            },
        }
    };
}

mod filegroup;
mod label_flag;

#[derive(Default)]
struct AnalysisPrintCapture {
    events: RefCell<Vec<EvaluationEvent>>,
}

impl AnalysisPrintCapture {
    fn into_batch(self) -> EventBatch {
        EventBatch::from_events(self.events.into_inner())
    }
}

impl PrintHandler for AnalysisPrintCapture {
    fn println(&self, location: PrintLocation, text: &str) -> starlark::Result<()> {
        let (file, line, column) = location.into_parts();
        self.events
            .borrow_mut()
            .push(EvaluationEvent::StarlarkPrint {
                location: StarlarkSourceLocation::new(file, line, column),
                text: text.into(),
            });
        Ok(())
    }
}

struct PreparedConfiguredConditions {
    values: Vec<ConfiguredAttributeCondition>,
    packages: Arc<[ConfiguredNodeKey]>,
}

async fn prepare_configured_attribute_conditions(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
    selector_labels: Vec<CanonicalLabel>,
    allow_direct_constraint_value: bool,
) -> AnalysisSemanticOutcome<PreparedConfiguredConditions> {
    if selector_labels.is_empty() {
        return analysis_semantic_complete(Ok(PreparedConfiguredConditions {
            values: Vec::new(),
            packages: Arc::from([]),
        }));
    }

    let condition_configuration = configuration.clone();
    let condition_workspace = workspace.dupe();
    let condition_outcomes = ctx
        .compute_join(selector_labels.iter().cloned(), |ctx, label| {
            let target = ConfiguredTargetKey::new(label.clone(), condition_configuration.clone());
            let key = if allow_direct_constraint_value {
                ConfiguredConditionKey::for_platform_selector(condition_workspace.dupe(), target)
            } else {
                ConfiguredConditionKey::new(condition_workspace.dupe(), target)
            }
            .expect("configured rule carries a structural configuration");
            Box::pin(async move { (label, ctx.compute(&key).await) })
        })
        .await;
    let mut all_need: Option<LoadingPreparationNeeds> = None;
    let mut first_outer = None;
    let mut first_error = None;
    let mut truth = SmallMap::with_capacity(condition_outcomes.len());
    for (label, outcome) in condition_outcomes {
        match outcome {
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(AnalysisError::message(format!(
                        "computing configured selector condition {label}: {error}"
                    )));
                }
            }
            Ok(LoadingPreparationOutcome::Need(need)) => {
                all_need = Some(match all_need {
                    Some(current) => current.try_union(&need).unwrap_or_else(|error| {
                        panic!(
                            "configured selector Needs must be structurally compatible: {error:?}"
                        )
                    }),
                    None => need,
                });
            }
            Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
                if first_outer.is_none() {
                    first_outer = Some(error);
                }
            }
            Ok(LoadingPreparationOutcome::Complete(Ok(result))) => match result.as_ref() {
                Ok(result) => {
                    truth.insert(label, *result == ConfiguredConditionMatch::Match);
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error.clone());
                    }
                }
            },
        }
    }
    if let Some(error) = first_outer {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(need) = all_need {
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = first_error {
        return analysis_semantic_complete(Err(error));
    }

    load_configured_condition_declarations(
        ctx,
        mode,
        workspace,
        configuration,
        selector_labels,
        &truth,
        allow_direct_constraint_value,
    )
    .await
}

async fn load_configured_condition_declarations(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
    labels: Vec<CanonicalLabel>,
    truth: &SmallMap<CanonicalLabel, bool>,
    allow_direct_constraint_value: bool,
) -> AnalysisSemanticOutcome<PreparedConfiguredConditions> {
    let outcomes = ctx
        .compute_join(labels.iter().cloned(), |ctx, label| {
            Box::pin(async move {
                let outcome = resolve_configured_condition_target(
                    ctx,
                    mode,
                    workspace,
                    configuration,
                    &label,
                    allow_direct_constraint_value,
                )
                .await;
                (label, outcome)
            })
        })
        .await;
    let mut all_need: Option<LoadingPreparationNeeds> = None;
    let mut first_outer = None;
    let mut first_error = None;
    let mut resolved = Vec::with_capacity(outcomes.len());
    for (label, outcome) in outcomes {
        match outcome {
            LoadingPreparationOutcome::Need(need) => {
                all_need = Some(match all_need {
                    Some(current) => current.try_union(&need).unwrap_or_else(|error| {
                        panic!(
                            "selector declaration Needs must be structurally compatible: {error:?}"
                        )
                    }),
                    None => need,
                });
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                if first_outer.is_none() {
                    first_outer = Some(error);
                }
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            LoadingPreparationOutcome::Complete(Ok(Ok((selected, inventory)))) => {
                resolved.push((label, selected, inventory));
            }
        }
    }
    if let Some(error) = first_outer {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(need) = all_need {
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = first_error {
        return analysis_semantic_complete(Err(error));
    }

    let mut conditions = Vec::with_capacity(labels.len());
    for (label, selected, inventory) in resolved {
        let loaded = match inventory.loaded() {
            Ok(loaded) => loaded,
            Err(error) => return analysis_semantic_complete(Err(package_inventory_error(error))),
        };
        let Some(target) = loaded
            .targets
            .iter()
            .find(|target| target.name == selected.target().as_str())
        else {
            return analysis_semantic_complete(Err(AnalysisError::target_not_found(
                selected,
                loaded.build_file.clone(),
            )));
        };
        let kind = match &target.kind {
            PackageTargetKind::ConfigSetting { declaration } => {
                let predicates = semantic_value!(
                    label_flag::predicates(
                        ctx,
                        mode,
                        workspace,
                        configuration,
                        loaded,
                        declaration
                    )
                    .await
                );
                ConfiguredAttributeConditionKind::ConfigSetting {
                    declaration: declaration.clone(),
                    normalized_flags: predicates.normalized,
                }
            }
            PackageTargetKind::NativeToolchain(NativeToolchainTarget::ConstraintValue {
                ..
            }) if allow_direct_constraint_value => {
                ConfiguredAttributeConditionKind::ConstraintValue
            }
            _ => {
                return analysis_semantic_complete(Err(AnalysisError::message(format!(
                    "target {label} is not a config_setting"
                ))));
            }
        };
        conditions.push(ConfiguredAttributeCondition {
            matches: *truth
                .get(&label)
                .expect("every completed condition stores truth"),
            label,
            kind,
        });
    }

    let packages = conditions
        .iter()
        .map(|condition| {
            ConfiguredNodeKey::configured(ConfiguredTargetKey::new(
                condition.label.clone(),
                configuration.clone(),
            ))
        })
        .collect::<Vec<_>>();

    analysis_semantic_complete(Ok(PreparedConfiguredConditions {
        values: conditions,
        packages: packages.into(),
    }))
}

async fn prepare_configured_rule_attributes(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    implementation: &StarlarkRuleImplementation,
    configuration: &ConfigurationKey,
    omitted_transition_outputs: &[slug_loading_v2::attrs::TransitionSetting],
    omit_unresolved_attributes: bool,
) -> AnalysisSemanticOutcome<(Vec<ResolvedRuleAttribute>, Arc<[ConfiguredNodeKey]>)> {
    let mut selector_labels = Vec::new();
    if let Some(config_dependencies) = implementation
        .values()
        .iter()
        .find(|value| value.declaration_name == "$config_dependencies")
    {
        config_dependencies.value.labels(&mut selector_labels);
    }
    let selector_labels = selector_labels
        .into_iter()
        .collect::<SmallSet<_>>()
        .into_iter()
        .collect();
    let conditions = match prepare_configured_attribute_conditions(
        ctx,
        mode,
        workspace,
        configuration,
        selector_labels,
        implementation.build_setting_definition().is_none(),
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
        LoadingPreparationOutcome::Complete(Err(error)) => {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            return analysis_semantic_complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(conditions))) => conditions,
    };

    let resolved = implementation
        .values()
        .iter()
        .zip(implementation.schema())
        .filter(|(attribute, _)| {
            if omitted_transition_outputs.is_empty() {
                return true;
            }
            !attribute.value.selector_key_labels().iter().any(|label| {
                conditions.values.iter().any(|condition| {
                    &condition.label == label
                        && condition
                            .config_setting_declaration()
                            .is_some_and(|declaration| {
                                omitted_transition_outputs.iter().any(|output| {
                                    if output.is_native_option() {
                                        output.canonical().target().as_str() == "platforms"
                                            && declaration
                                                .values()
                                                .value()
                                                .iter()
                                                .any(|(name, _)| name == "platforms")
                                    } else {
                                        declaration
                                            .flag_values()
                                            .value()
                                            .iter()
                                            .any(|(setting, _)| setting == output.canonical())
                                    }
                                })
                            })
                })
            })
        })
        .filter_map(|(attribute, schema)| {
            match resolve_shared_configured_attribute(&attribute.value, &conditions.values) {
                Ok(value) => Some(Ok(ResolvedRuleAttribute {
                    declaration_name: attribute.declaration_name.clone(),
                    kind: schema.kind(),
                    sequence: schema.transition().is_some()
                        || matches!(schema.kind(), AttributeKind::LabelList),
                    value,
                })),
                Err(_) if omit_unresolved_attributes => None,
                Err(error) => Some(Err(AnalysisError::message(format!(
                    "resolving configured attribute `{}`: {error}",
                    attribute.declaration_name
                )))),
            }
        })
        .collect::<Result<Vec<_>, _>>();
    analysis_semantic_complete(resolved.map(|values| (values, conditions.packages)))
}

async fn root_declared_dependency_keys(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    package: &LoadedPackage,
    implementation: &StarlarkRuleImplementation,
    configured_target: &ConfiguredTargetKey,
    resolved_attributes: &[ResolvedRuleAttribute],
    exec_configurations: Option<&BTreeMap<ConfiguredExecGroup, ConfigurationKey>>,
) -> AnalysisSemanticOutcome<Vec<DeclaredDependencyKey>> {
    let mut dependencies = Vec::new();
    // Ordinary preparation resolves every attribute in the loaded schema order.
    // The partial transition attribute projection never enters this step.
    let schema = implementation.schema();
    assert_eq!(
        resolved_attributes.len(),
        schema.len(),
        "ordinary configured attributes must align with the loaded schema"
    );
    for ((value, schema), loaded) in resolved_attributes
        .iter()
        .zip(schema)
        .zip(implementation.values())
    {
        debug_assert_eq!(value.declaration_name.as_str(), schema.declaration_name());
        debug_assert_eq!(value.declaration_name, loaded.declaration_name);
        if !schema.ordinary_dependency() {
            continue;
        }
        if schema.declaration_name() == "$config_dependencies" {
            continue;
        }
        // Retain the Bazel tools allowlist in loading/query topology, but the
        // current Rust-native analysis subset has no permission-check action
        // and cannot configure external repositories yet.
        if schema.declaration_name() == "$allowlist_function_transition" {
            continue;
        }
        let (configuration, dependency) = match schema.dependency_configuration() {
            AttributeDependencyConfiguration::Target => (
                configured_target.configuration().clone(),
                ConfiguredAttributeDependency::Target,
            ),
            AttributeDependencyConfiguration::Exec => {
                let Some(configuration) = exec_configurations
                    .and_then(|configurations| configurations.get(&ConfiguredExecGroup::Default))
                else {
                    return analysis_semantic_complete(Err(AnalysisError::new(format!(
                        "internal error: exec dependency `{}` was prepared before execution-platform selection",
                        value.declaration_name
                    ))));
                };
                (
                    configuration.clone(),
                    ConfiguredAttributeDependency::Exec(ConfiguredExecGroup::Default),
                )
            }
            AttributeDependencyConfiguration::ExecGroup(group) => {
                let identity = ConfiguredExecGroup::Named(group.clone());
                let Some(configuration) =
                    exec_configurations.and_then(|configurations| configurations.get(&identity))
                else {
                    return analysis_semantic_complete(Err(AnalysisError::new(format!(
                        "configured dependency `{}` names unknown execution group '{group}'",
                        value.declaration_name
                    ))));
                };
                (
                    configuration.clone(),
                    ConfiguredAttributeDependency::Exec(identity),
                )
            }
            AttributeDependencyConfiguration::Starlark(transition) => {
                let configuration = match configured_dependency_configuration(
                    ctx,
                    mode,
                    workspace,
                    configured_target.configuration(),
                    transition,
                    resolved_attributes,
                )
                .await
                {
                    LoadingPreparationOutcome::Need(need) => {
                        return LoadingPreparationOutcome::Need(need);
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        return LoadingPreparationOutcome::Complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                        return analysis_semantic_complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Ok(configuration))) => configuration,
                };
                (
                    configuration,
                    ConfiguredAttributeDependency::Starlark {
                        outputs: transition
                            .outputs()
                            .iter()
                            .map(|setting| setting.canonical().clone())
                            .collect::<Vec<_>>()
                            .into(),
                        exec_group: None,
                    },
                )
            }
        };
        let path_flavor = match schema.file_admissibility().suffixes() {
            Some(_) => match configured_dependency_path_flavor(
                &configuration,
                value.declaration_name.as_str(),
            ) {
                Ok(path_flavor) => Some(path_flavor),
                Err(error) => return analysis_semantic_complete(Err(error)),
            },
            None => None,
        };
        let attribute_start = dependencies.len();
        value.value.visit_label_owners(&mut |label| {
            let node = if label.package() == configured_target.label().package()
                && package
                    .targets
                    .iter()
                    .find(|target| target.name == label.target().as_str())
                    .is_none()
            {
                ConfiguredNodeKey::from_null_label_owner(label)
            } else {
                ConfiguredNodeKey::configured(ConfiguredTargetKey::from_label_owner(
                    label,
                    configuration.clone(),
                ))
            };
            dependencies.push(DeclaredDependencyKey {
                attribute: CompactString::from(value.declaration_name.as_str()),
                attribute_index: u32::try_from(dependencies.len() - attribute_start)
                    .expect("attribute dependency index fits u32"),
                node,
                dependency: dependency.clone(),
                hidden: false,
                provenance: loaded.provenance,
                source_admitted: schema.file_admissibility().admits_direct_file(),
                path_flavor,
                validation: Some(ConfiguredDependencyValidation::new(
                    schema.kind(),
                    schema.file_admissibility().clone(),
                    schema.skip_analysis_time_filetype_check(),
                    schema.silent_ruleclass_filter(),
                    schema.allowed_rule_classes().cloned(),
                    schema.executable(),
                    schema.required_providers().clone(),
                )),
                configured_row: None,
            });
        });
    }
    analysis_semantic_complete(Ok(dependencies))
}

fn configured_dependency_path_flavor(
    configuration: &ConfigurationKey,
    attribute: &str,
) -> Result<HostPathFlavor, AnalysisError> {
    configuration
        .slug_configuration()
        .ok_or_else(|| {
            AnalysisError::message(format!(
                "configured dependency `{attribute}` is missing structural configuration"
            ))
        })?
        .configured_action_path_flavor()
        .map_err(|error| {
            AnalysisError::message(format!(
                "configured dependency `{attribute}` is missing structural Host path flavor: {error}"
            ))
        })
}

async fn configured_dependency_configuration(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
    transition: &TransitionDefinition,
    attributes: &[ResolvedRuleAttribute],
) -> AnalysisSemanticOutcome<ConfigurationKey> {
    let rows = semantic_value!(
        prepare_starlark_transition_settings(ctx, mode, workspace, transition).await
    );
    let configurations =
        match evaluate_starlark_transition(transition, &rows, attributes, configuration) {
            Ok(configurations) => configurations,
            Err(error) => return analysis_semantic_complete(Err(AnalysisError::message(error))),
        };
    let [candidate] = configurations.as_slice() else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "attribute transition must return exactly one configuration",
        )));
    };
    semantic_value!(validate_transition_platform(ctx, workspace, configuration, candidate).await);
    analysis_semantic_complete(Ok(candidate.clone()))
}

async fn prepare_starlark_transition_settings(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    transition: &TransitionDefinition,
) -> AnalysisSemanticOutcome<Vec<PreparedTransitionSetting>> {
    let mut canonical = SmallSet::new();
    let mut rows = Vec::new();
    for setting in transition.inputs().iter().chain(transition.outputs()) {
        if !canonical.insert(setting.canonical().clone()) {
            continue;
        }
        if setting.is_native_option() {
            let Some(row) = PreparedTransitionSetting::native(setting) else {
                return analysis_semantic_complete(Err(AnalysisError::message(format!(
                    "unsupported native transition setting {}",
                    setting.declared()
                ))));
            };
            rows.push(row);
            continue;
        }
        let declaration = semantic_value!(
            build_setting_declaration(ctx, mode, workspace, setting.canonical()).await
        );
        rows.push(PreparedTransitionSetting::BuildSetting {
            setting: setting.clone(),
            declaration,
        });
    }
    analysis_semantic_complete(Ok(rows))
}

async fn validate_transition_platform(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    previous: &ConfigurationKey,
    candidate: &ConfigurationKey,
) -> AnalysisSemanticOutcome<()> {
    let Some(previous) = previous.slug_configuration() else {
        return analysis_semantic_complete(Ok(()));
    };
    let Some(candidate_structural) = candidate.slug_configuration() else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "transition changed structural configuration into a legacy configuration",
        )));
    };
    let previous = match previous.target_platform_label() {
        Ok(label) => label,
        Err(error) => {
            return analysis_semantic_complete(Err(AnalysisError::message(error.to_string())));
        }
    };
    let candidate_label = match candidate_structural.target_platform_label() {
        Ok(label) => label,
        Err(error) => {
            return analysis_semantic_complete(Err(AnalysisError::message(error.to_string())));
        }
    };
    if previous == candidate_label {
        return analysis_semantic_complete(Ok(()));
    }
    let key = match ConfiguredPlatformKey::new(
        workspace.dupe(),
        ConfiguredTargetKey::new(candidate_label, candidate.clone()),
    ) {
        Ok(key) => key,
        Err(error) => return analysis_semantic_complete(Err(error)),
    };
    match ctx.compute(&key).await {
        Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
        Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
            LoadingPreparationOutcome::Complete(Err(error))
        }
        Ok(LoadingPreparationOutcome::Complete(Ok(result))) => match result.as_ref() {
            Ok(_) => analysis_semantic_complete(Ok(())),
            Err(error) => analysis_semantic_complete(Err(error.clone())),
        },
        Err(error) => analysis_semantic_complete(Err(AnalysisError::message(format!(
            "validating transition target platform through DICE: {error}"
        )))),
    }
}

async fn rule_transition_delegate(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    implementation: &StarlarkRuleImplementation,
    configured_target: &ConfiguredTargetKey,
    transition: &TransitionDefinition,
) -> AnalysisSemanticOutcome<Option<ConfiguredTargetKey>> {
    let (attributes, _) = semantic_value!(
        prepare_configured_rule_attributes(
            ctx,
            mode,
            workspace,
            implementation,
            configured_target.configuration(),
            transition.outputs(),
            true,
        )
        .await
    );
    let rows = semantic_value!(
        prepare_starlark_transition_settings(ctx, mode, workspace, transition).await
    );
    let first = match evaluate_starlark_transition(
        transition,
        &rows,
        &attributes,
        configured_target.configuration(),
    ) {
        Ok(configurations) => configurations,
        Err(error) => return analysis_semantic_complete(Err(AnalysisError::message(error))),
    };
    let [first] = first.as_slice() else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "rule transition must return exactly one configuration",
        )));
    };
    if first == configured_target.configuration() {
        return analysis_semantic_complete(Ok(None));
    }
    semantic_value!(
        validate_transition_platform(ctx, workspace, configured_target.configuration(), first)
            .await
    );
    let second = match evaluate_starlark_transition(transition, &rows, &attributes, first) {
        Ok(configurations) => configurations,
        Err(error) => return analysis_semantic_complete(Err(AnalysisError::message(error))),
    };
    let [second] = second.as_slice() else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "rule transition must return exactly one configuration on its idempotency check",
        )));
    };
    semantic_value!(validate_transition_platform(ctx, workspace, first, second).await);
    let delegated = configured_target.reconfigure(first.clone(), first == second);
    let delegated = match configured_target.toolchain_execution_platform() {
        Some(platform) => delegated.with_toolchain_execution_platform(platform.clone()),
        None => delegated,
    };
    analysis_semantic_complete(Ok(Some(delegated)))
}

async fn maybe_compute_rule_transition_delegate(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    implementation: &StarlarkRuleImplementation,
    configured_target: &ConfiguredTargetKey,
) -> Option<RootAnalysisDriverValue> {
    if !configured_target.should_apply_rule_transition() {
        return None;
    }
    let transition = implementation.incoming_transition()?;
    let delegated = match rule_transition_delegate(
        ctx,
        mode,
        workspace,
        implementation,
        configured_target,
        transition,
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => {
            return Some(LoadingPreparationOutcome::Need(need));
        }
        LoadingPreparationOutcome::Complete(Err(error)) => {
            return Some(LoadingPreparationOutcome::Complete(Err(error)));
        }
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            return Some(root_analysis_driver_complete(Err(error)));
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(None))) => return None,
        LoadingPreparationOutcome::Complete(Ok(Ok(Some(delegated)))) => delegated,
    };
    Some(
        compute_configured_node_child(
            ctx,
            mode,
            workspace.dupe(),
            ConfiguredNodeKey::configured(delegated),
        )
        .await,
    )
}

async fn prepare_declared_dependency_keys(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    dependencies: &mut [DeclaredDependencyKey],
) -> AnalysisSemanticOutcome<SmallMap<ConfiguredNodeKey, ConfiguredNodeAnalysisKey>> {
    let mut unique = SmallMap::with_capacity(dependencies.len());
    let mut package_slots = SmallMap::new();
    for dependency in dependencies.iter() {
        let (source_admitted, _) = unique.entry(&dependency.node).or_insert_with(|| {
            let slot = dependency
                .node
                .configured_target()
                .filter(|target| target.configuration().slug_configuration().is_some())
                .map(|target| {
                    let next = package_slots.len();
                    *package_slots
                        .entry(target.label().package())
                        .or_insert(next)
                });
            (false, slot)
        });
        *source_admitted |= dependency.source_admitted;
    }
    let package_outcomes = ctx
        .compute_join(package_slots.into_keys(), |ctx, package| {
            Box::pin(async move {
                compute_configured_package_input(
                    ctx,
                    mode,
                    workspace.dupe(),
                    package.clone(),
                    CONFIGURED_TARGET_PACKAGE_CONTEXT,
                )
                .await
            })
        })
        .await;
    let mut all_need: Option<LoadingPreparationNeeds> = None;
    let mut first_outer = None;
    // Package slots follow the first occurrence of each package in the target
    // order. Each slot contributes its outer outcome once before target work.
    for outcome in &package_outcomes {
        match outcome {
            LoadingPreparationOutcome::Need(need) => {
                all_need = Some(match all_need {
                    Some(current) => current.try_union(need).unwrap_or_else(|error| {
                        panic!(
                            "root analysis dependency preparation Needs must be structurally compatible: \
                             {error:?}"
                        )
                    }),
                    None => need.dupe(),
                });
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                first_outer.get_or_insert(error);
            }
            LoadingPreparationOutcome::Complete(Ok(_)) => {}
        }
    }
    if let Some(error) = first_outer {
        return LoadingPreparationOutcome::Complete(Err(error.clone()));
    }
    if let Some(need) = all_need {
        return LoadingPreparationOutcome::Need(need);
    }
    let mut normalizations = SmallMap::new();
    let mut prepared = SmallMap::with_capacity(unique.len());
    // Resolve semantic outcomes in dependency order, including errors in a
    // shared inventory whose first target may have been valid.
    for (requested, (source_admitted, package_slot)) in unique {
        let result = match (requested, package_slot) {
            (ConfiguredNodeKey::Configured(target), Some(slot)) => {
                let LoadingPreparationOutcome::Complete(Ok(inventory)) = &package_outcomes[slot]
                else {
                    unreachable!("package frontier was already resolved");
                };
                inventory
                    .as_ref()
                    .map_err(Clone::clone)
                    .and_then(|inventory| {
                        let node = if inventory_admits_null_node(
                            target.label(),
                            source_admitted,
                            inventory,
                        )? {
                            ConfiguredNodeKey::from_null_label_owner(target.label_owner().clone())
                        } else {
                            ConfiguredNodeKey::configured(
                                target.reconfigure(target.configuration().clone(), true),
                            )
                        };
                        ConfiguredNodeAnalysisKey::new(workspace.dupe(), node)
                    })
            }
            (ConfiguredNodeKey::Configured(_), None) => Err(AnalysisError::message(
                STRUCTURAL_NODE_CONFIGURATION_REQUIRED,
            )),
            (ConfiguredNodeKey::Null(_), _) => {
                ConfiguredNodeAnalysisKey::new(workspace.dupe(), requested.clone())
            }
        };
        let key = match result {
            Ok(key) => key,
            Err(error) => return analysis_semantic_complete(Err(error)),
        };
        if requested != &key.node {
            normalizations.insert(requested.clone(), key.node.clone());
        }
        prepared.insert(key.node.clone(), key);
    }
    if !normalizations.is_empty() {
        for dependency in dependencies {
            if let Some(normalized) = normalizations.get(&dependency.node) {
                dependency.node = normalized.clone();
            }
        }
    }
    analysis_semantic_complete(Ok(prepared))
}

trait ComputedAnalysis {
    fn result(&self) -> &ConfiguredNodeResult;
}

impl ComputedAnalysis for ConfiguredNodeResult {
    fn result(&self) -> &ConfiguredNodeResult {
        self
    }
}

impl ComputedAnalysis for Arc<ConfiguredNodeResult> {
    fn result(&self) -> &ConfiguredNodeResult {
        self
    }
}

fn collect_runfiles_packages<'a>(
    package: &LoadedPackage,
    edges: &[crate::configured_target::ConfiguredEdge],
    children: impl IntoIterator<Item = &'a ConfiguredNodeResult>,
    extra_rows: impl IntoIterator<Item = RunfilesPackageClosureRow>,
) -> Result<slug_build_api_v2::RunfilesPackageDepset, AnalysisError> {
    let mut collector = RunfilesPackageCollector::default();
    collector.add_direct(package.runfiles_package().clone());
    for row in children
        .into_iter()
        .map(RunfilesPackageClosureRow::from_result)
        .chain(extra_rows)
    {
        collector.add_configured(row);
    }
    collector.finish(edges).map_err(AnalysisError::message)
}

fn native_configured_result(
    package: &LoadedPackage,
    key: ConfiguredNodeKey,
    kind: ConfiguredNodeKind,
    providers: ProviderCollection,
    rule_capability: Option<slug_loading_v2::RuleCapability>,
    edges: Vec<crate::configured_target::ConfiguredEdge>,
    children: &[Arc<ConfiguredNodeResult>],
    extra_rows: &[RunfilesPackageClosureRow],
) -> Result<ConfiguredNodeResult, AnalysisError> {
    let runfiles_packages = if edges.is_empty() && children.is_empty() && extra_rows.is_empty() {
        package.runfiles_package_leaf().clone()
    } else {
        collect_runfiles_packages(
            package,
            &edges,
            children.iter().map(Arc::as_ref),
            extra_rows.iter().cloned(),
        )?
    };
    Ok(
        ConfiguredNodeResult::new_native(key, kind, providers, rule_capability, runfiles_packages)
            .with_edges(edges),
    )
}

fn configured_file_path(label: &CanonicalLabel) -> String {
    let package = label.package().package().as_str();
    if package.is_empty() {
        label.target().as_str().to_owned()
    } else {
        format!("{package}/{}", label.target())
    }
}

fn file_target_providers(
    default: DefaultInfo,
    generator: Option<&ConfiguredNodeResult>,
) -> ProviderCollection {
    let mut providers = vec![ProviderValue::DefaultInfo(default)];
    if let Some(validation) = generator
        .and_then(|generator| generator.providers().output_group_info())
        .and_then(|groups| groups.groups().get("_validation"))
        .filter(|validation| !validation.is_empty())
    {
        providers.push(ProviderValue::OutputGroupInfo(
            OutputGroupInfo::new([("_validation", validation.clone())])
                .expect("generator validation group already contains only artifacts"),
        ));
    }
    ProviderCollection::new(providers)
        .expect("file target has one DefaultInfo and optional output groups")
}

fn configured_target_analysis_value(
    result: &ConfiguredNodeResult,
) -> Result<AnalysisValue, AnalysisError> {
    let identity = result.actual_configured_target().map_or_else(
        || AnalysisTargetIdentity::null(result.actual_target().label().clone()),
        |key| AnalysisTargetIdentity::from(crate::analysis_value::analysis_configured_key(key)),
    );
    let identity = identity
        .with_repr_kind(
            crate::analysis_value::target_repr_kind(*result.kind()),
            result.key().label(),
        )
        .map_err(AnalysisError::message)?;
    Ok(AnalysisValue::configured_target(
        ConfiguredTargetValue::new(identity, result.providers().clone()),
    ))
}

fn derived_artifact(owner: &ConfiguredTargetKey, path: impl Into<String>) -> AnalysisArtifact {
    let root = slug_build_api_v2::DerivedArtifactRoot::bin(
        owner
            .configuration()
            .slug_configuration()
            .expect("generated target has structural configuration")
            .clone(),
    )
    .expect("generated target has admitted output root");
    let path = slug_build_api_v2::repository_relative_output_path(
        owner.label().package().repo(),
        &path.into(),
    );
    AnalysisArtifact::Derived {
        owner: crate::analysis_value::analysis_configured_key(owner),
        output: ActionOutput::new(root, path, ActionOutputKind::File),
    }
}

fn configured_executable_provider(
    result: &ConfiguredNodeResult,
) -> Result<FilesToRunProvider, AnalysisError> {
    let provider = result
        .providers()
        .default_info()
        .map(|info| info.files_to_run().clone())
        .ok_or_else(|| {
            AnalysisError::message(format!(
                "configured dependency {} did not retain FilesToRunProvider",
                result.key().label()
            ))
        })?;
    if provider.executable().is_none() {
        return Err(AnalysisError::message(format!(
            "configured dependency {} did not retain an executable File",
            result.key().label()
        )));
    }
    Ok(provider)
}

fn configured_attribute_item(
    row: &crate::subrule::ConfiguredDependencyRow,
    result: &ConfiguredNodeResult,
) -> Result<AnalysisValue, AnalysisError> {
    if row.executable() {
        return Ok(AnalysisValue::provider(
            configured_executable_provider(result)?.to_occurrence(),
        ));
    }
    if row.allow_single_file() {
        let artifacts = result
            .providers()
            .default_info()
            .map(DefaultInfo::file_artifacts)
            .unwrap_or_default();
        let [artifact] = artifacts.as_slice() else {
            return Err(AnalysisError::message(format!(
                "configured dependency {} did not retain exactly one File",
                result.key().label()
            )));
        };
        return Ok(AnalysisValue::artifact(artifact.clone()));
    }
    configured_target_analysis_value(result)
}

fn prepare_configured_attributes<T: ComputedAnalysis>(
    rows: &[crate::subrule::ConfiguredDependencyRow],
    keys: &[DeclaredDependencyKey],
    dispositions: &[ConfiguredDependencyDisposition],
    computed: &SmallMap<ConfiguredNodeKey, T>,
) -> Result<Vec<PreparedConfiguredAttribute>, AnalysisError> {
    rows.iter()
        .map(|row| {
            let values = keys
                .iter()
                .zip(dispositions)
                .filter(|(dependency, disposition)| {
                    dependency.configured_row == Some(row.index)
                        && **disposition == ConfiguredDependencyDisposition::Visible
                })
                .map(|(dependency, _)| {
                    let result = computed.get(&dependency.node).ok_or_else(|| {
                        AnalysisError::new(format!(
                            "internal error: configured attribute result missing for `{}`",
                            dependency.node
                        ))
                    })?;
                    configured_attribute_item(row, result.result())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let value = match row.kind {
                AttributeKind::Label => values
                    .into_iter()
                    .next()
                    .unwrap_or_else(AnalysisValue::none),
                AttributeKind::LabelList => AnalysisValue::list(values),
                _ => unreachable!("configured dependency row kinds were validated"),
            };
            Ok(PreparedConfiguredAttribute {
                owner: row.owner.clone(),
                user_name: row.user_name.clone(),
                executable: row.executable(),
                value,
            })
        })
        .collect()
}

fn finish_analysis<T>(
    package: &LoadedPackage,
    target: &slug_loading_v2::PackageTarget,
    workspace_status: Arc<slug_build_api_v2::WorkspaceStatusArtifacts>,
    configured_target: &ConfiguredTargetKey,
    edge_storage: Option<Arc<slug_build_api_v2::published_value::PackedEdgeStorage>>,
    resolved_attributes: Vec<ResolvedRuleAttribute>,
    declared_dependency_keys: &[DeclaredDependencyKey],
    configured_rows: &[crate::subrule::ConfiguredDependencyRow],
    computed: &SmallMap<ConfiguredNodeKey, T>,
    selector_packages: &[ConfiguredNodeKey],
    candidate_execution_platforms: Option<Vec<ConfiguredTargetKey>>,
    known_preferred_execution_platform: Option<ConfiguredTargetKey>,
    normalized_exec_groups: &NormalizedExecGroupCollection,
    prepared_groups: Vec<PreparedToolchain>,
    capture_events: bool,
    event_batch: &mut Option<EventBatch>,
) -> Result<ConfiguredNodeResult, AnalysisError>
where
    T: ComputedAnalysis,
{
    let PackageTargetKind::StarlarkRule(implementation) = &target.kind else {
        return Err(AnalysisError::message(
            "configured target stopped being a Starlark rule",
        ));
    };
    let visibility = package.effective_visibility(target);
    let visibility_labels = visibility
        .as_ref()
        .map_or(&[][..], |visibility| visibility.dependency_labels());
    for label in visibility_labels {
        require_root_delegating_reference(label, "declaring visibility")?;
    }
    let mut resolved_attributes = resolved_attributes;
    for row in configured_rows.iter().filter(|row| row.owner.is_none()) {
        let attribute = resolved_attributes
            .iter_mut()
            .find(|attribute| attribute.declaration_name == row.attribute)
            .ok_or_else(|| {
                AnalysisError::message(format!(
                    "configured rule attribute `{}` is missing from resolved attributes",
                    row.attribute
                ))
            })?;
        attribute.value = Arc::new(match row.kind {
            AttributeKind::Label => row
                .labels
                .first()
                .cloned()
                .map(CoercedAttributeValue::Label)
                .unwrap_or(CoercedAttributeValue::None),
            AttributeKind::LabelList => {
                CoercedAttributeValue::LabelList(row.labels.iter().cloned().collect())
            }
            _ => unreachable!("configured dependency row kinds were validated"),
        });
    }
    let mut dependencies = Vec::new();
    let mut edges = Vec::with_capacity(declared_dependency_keys.len() + visibility_labels.len());
    // Bazel 9.2 Util.findImplicitDeps subtracts authored prerequisites
    // after RuleContext filters them, using the resolved original target
    // and configuration rather than an attribute spelling or position.
    let mut explicit_endpoints = SmallMap::<&ConfiguredNodeKey, bool>::new();
    let dependency_dispositions = declared_dependency_keys
        .iter()
        .map(|dependency| {
            let result = computed.get(&dependency.node).ok_or_else(|| {
                AnalysisError::new(format!(
                    "internal error: dependency result missing for `{}`",
                    dependency.node
                ))
            })?;
            let result = result.result();
            let disposition = validate_configured_dependency(dependency, result)?;
            if disposition == ConfiguredDependencyDisposition::Visible {
                *explicit_endpoints.entry(result.key()).or_insert(false) |=
                    dependency.provenance == AttributeProvenance::Explicit;
            }
            Ok::<_, AnalysisError>(disposition)
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (attribute, schema) in resolved_attributes.iter().zip(implementation.schema()) {
        debug_assert_eq!(
            attribute.declaration_name.as_str(),
            schema.declaration_name()
        );
        if !schema.allow_empty() && attribute.value.collection_is_empty() == Some(true) {
            return Err(AnalysisError::message(format!(
                "attribute `{}` must be non empty",
                attribute.declaration_name
            )));
        }
    }
    let configured_attributes = prepare_configured_attributes(
        configured_rows,
        declared_dependency_keys,
        &dependency_dispositions,
        computed,
    )?;
    for (dependency, disposition) in declared_dependency_keys
        .iter()
        .zip(&dependency_dispositions)
    {
        let result = computed.get(&dependency.node).ok_or_else(|| {
            AnalysisError::new(format!(
                "internal error: dependency result missing for `{}`",
                dependency.node
            ))
        })?;
        let kind = crate::configured_target::ConfiguredEdgeKind::Attribute {
            attribute: dependency.attribute.clone(),
            index: dependency.attribute_index,
            hidden: dependency.hidden,
            dependency: dependency.dependency.clone(),
        };
        if !dependency.hidden {
            let filtered = *disposition == ConfiguredDependencyDisposition::Filtered;
            let executable = if filtered {
                None
            } else {
                implementation
                    .schema()
                    .iter()
                    .find(|schema| schema.declaration_name() == dependency.attribute)
                    .filter(|schema| schema.executable())
                    .map(|_| configured_executable_provider(result.result()))
                    .transpose()?
            };
            dependencies.push(PreparedDependency {
                key: result.result().actual_target().clone(),
                requested: result.result().key().label().clone(),
                repr_kind: crate::analysis_value::target_repr_kind(*result.result().kind()),
                providers: result.result().providers().clone(),
                attribute: dependency.attribute.clone(),
                filtered,
                executable,
            });
        }
        let endpoint = result.result().key();
        // A solely silently filtered prerequisite is absent from both
        // sets. It still has a raw edge in the configured query graph.
        let implicit = explicit_endpoints.get(endpoint) == Some(&false);
        edges.push(
            crate::configured_target::ConfiguredEdge::new(endpoint.clone(), kind)
                .with_attribute_visibility(dependency.provenance, implicit),
        );
    }
    drop(explicit_endpoints);
    edges.extend(visibility_labels.iter().cloned().map(|label| {
        crate::configured_target::ConfiguredEdge::new(
            ConfiguredNodeKey::null(label),
            crate::ConfiguredEdgeKind::rule_visibility(&target.visibility),
        )
    }));
    let default_prepared = normalized_exec_groups
        .rows()
        .iter()
        .zip(&prepared_groups)
        .find_map(|(group, prepared)| {
            (group.identity() == &ConfiguredExecGroup::Default).then_some(prepared)
        })
        .expect("normalized execution groups retain Default");
    let toolchain_context = default_prepared.action_context.toolchain().cloned();
    let target_platform = default_prepared.target_platform.dupe();
    let platform_cpu = target_platform_cpu(&target_platform);
    for prepared in &prepared_groups {
        if let Some(context) = prepared.action_context.toolchain() {
            for row in context.rows() {
                edges.push(crate::configured_target::ConfiguredEdge::new(
                    row.requested().clone().into(),
                    crate::configured_target::ConfiguredEdgeKind::ToolchainRequirement,
                ));
                if let Some(selection) = row.selected() {
                    edges.push(crate::configured_target::ConfiguredEdge::new(
                        selection.implementation().clone().into(),
                        crate::configured_target::ConfiguredEdgeKind::SelectedToolchainImplementation,
                    ));
                }
            }
        }
    }
    edges.extend(
        candidate_execution_platforms
            .iter()
            .flatten()
            .cloned()
            .enumerate()
            .map(|(index, platform)| {
                crate::configured_target::ConfiguredEdge::new(
                    platform.into(),
                    crate::configured_target::ConfiguredEdgeKind::CandidateExecutionPlatform {
                        index: u32::try_from(index)
                            .expect("execution-platform candidate index fits u32"),
                    },
                )
            }),
    );
    let mut runfiles_collector = RunfilesPackageCollector::default();
    runfiles_collector.add_direct(package.runfiles_package().clone());
    let mut add_computed = |key: &ConfiguredNodeKey| -> Result<(), AnalysisError> {
        let result = computed.get(key).ok_or_else(|| {
            AnalysisError::message(format!(
                "internal error: semantic dependency runfiles closure missing for `{key}`"
            ))
        })?;
        runfiles_collector.add_configured(RunfilesPackageClosureRow::from_result(result.result()));
        Ok(())
    };
    for dependency in declared_dependency_keys {
        add_computed(&dependency.node)?;
    }
    for label in visibility_labels {
        add_computed(&ConfiguredNodeKey::null(label.clone()))?;
    }
    for selector in selector_packages {
        add_computed(selector)?;
        let endpoint = computed
            .get(selector)
            .expect("admitted condition")
            .result()
            .key();
        edges.push(crate::ConfiguredEdge::new(
            endpoint.clone(),
            crate::ConfiguredEdgeKind::SelectorCondition,
        ));
    }
    drop(add_computed);
    for group in &prepared_groups {
        for row in group.runfiles_packages.iter() {
            runfiles_collector.add_configured(row.clone());
        }
    }
    let runfiles_packages = runfiles_collector
        .finish(&edges)
        .map_err(AnalysisError::message)?;
    let print_capture = capture_events.then(AnalysisPrintCapture::default);
    let label = configured_target.label();
    let candidates = candidate_execution_platforms
        .clone()
        .expect("configured rules retain execution-platform candidates");
    let toolchain_topology = ToolchainTopology::new_with_known_preferred_execution_platform(
        candidates,
        known_preferred_execution_platform,
        toolchain_context,
    )
    .expect("selected execution platform came from a candidate or known preference");
    let exec_group_rows = normalized_exec_groups
        .rows()
        .iter()
        .zip(&prepared_groups)
        .map(|(normalized, prepared)| {
            ConfiguredExecGroupRow::from_normalized(
                normalized,
                prepared.action_context.clone(),
                prepared.runfiles_packages.clone(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(AnalysisError::message)?;
    let exec_groups = ConfiguredExecGroupCollection::from_normalized(
        exec_group_rows,
        normalized_exec_groups,
        toolchain_topology,
    )
    .map_err(AnalysisError::message)?;
    let value = evaluate_loaded_rule(
        package,
        workspace_status,
        target,
        configured_target.clone(),
        edge_storage,
        label.package().package().as_str(),
        dependencies,
        resolved_attributes,
        configured_attributes,
        exec_groups.clone(),
        target_platform,
        platform_cpu,
        runfiles_packages,
        print_capture
            .as_ref()
            .map(|capture| capture as &dyn PrintHandler),
    );
    *event_batch = print_capture.map(AnalysisPrintCapture::into_batch);
    value
        .map_err(|error| AnalysisError::from_loaded_rule_error(error, event_batch.as_ref()))
        .map(|result| result.with_edges(edges).with_exec_groups(exec_groups))
}

#[cfg(test)]
fn root_analysis_complete(
    result: Result<ConfiguredNodeResult, AnalysisError>,
) -> RootAnalysisKeyValue {
    LoadingPreparationOutcome::Complete(Arc::new(result.map(Arc::new)))
}

fn root_analysis_driver_complete(
    result: Result<ConfiguredNodeResult, AnalysisError>,
) -> RootAnalysisDriverValue {
    LoadingPreparationOutcome::Complete(Ok(Arc::new(result.map(Arc::new))))
}

fn project_legacy_analysis(value: RootAnalysisDriverValue) -> RootAnalysisKeyValue {
    match value {
        LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
        LoadingPreparationOutcome::Complete(Ok(value)) => {
            LoadingPreparationOutcome::Complete(value)
        }
        LoadingPreparationOutcome::Complete(Err(error)) => {
            panic!("legacy configured analysis produced frontier error: {error}")
        }
    }
}

fn native_empty_providers() -> slug_build_api_v2::ProviderCollection {
    slug_build_api_v2::ProviderCollection::from_values(Vec::new(), false)
        .expect("an explicitly non-required provider collection may be empty")
}

fn platform_semantic_fact(
    package: &LoadedPackage,
    target: &str,
    label: &CanonicalLabel,
) -> Result<PlatformSemanticFact, AnalysisError> {
    let attrs = package.native_attributes(target).ok_or_else(|| {
        AnalysisError::new(format!(
            "platform {label} has no retained native attributes"
        ))
    })?;
    for name in [
        "parents",
        "remote_execution_properties",
        "flags",
        "required_settings",
        "check_toolchain_types",
        "allowed_toolchain_types",
    ] {
        let value = &attrs
            .get(name)
            .ok_or_else(|| AnalysisError::new(format!("platform {label} has no {name} fact")))?
            .1
            .value;
        let is_default = match value {
            CoercedAttributeValue::LabelList(values) => values.is_empty(),
            CoercedAttributeValue::String(value) => value.is_empty(),
            CoercedAttributeValue::StringList(values) => values.is_empty(),
            CoercedAttributeValue::Boolean(value) => !value,
            _ => false,
        };
        if !is_default {
            return Err(AnalysisError::new(format!(
                "platform {label} has unsupported nondefault attribute {name}"
            )));
        }
    }
    match &attrs
        .get("exec_properties")
        .ok_or_else(|| AnalysisError::new(format!("platform {label} has no exec_properties fact")))?
        .1
        .value
    {
        CoercedAttributeValue::StringDict(values) => {
            let mut values = values.iter().cloned().collect::<Vec<_>>();
            values.sort_by(|left, right| left.0.cmp(&right.0));
            if values.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                return Err(AnalysisError::new(format!(
                    "platform {label} has duplicate exec_properties keys"
                )));
            }
            Ok(PlatformSemanticFact {
                exec_properties: values.into(),
                missing_toolchain_error: match &attrs
                    .get("missing_toolchain_error")
                    .ok_or_else(|| {
                        AnalysisError::new(format!(
                            "platform {label} has no missing_toolchain_error fact"
                        ))
                    })?
                    .1
                    .value
                {
                    CoercedAttributeValue::String(value) if !value.is_empty() => {
                        Some(Arc::from(value.as_str()))
                    }
                    CoercedAttributeValue::String(_) => None,
                    _ => {
                        return Err(AnalysisError::new(format!(
                            "platform {label} has invalid missing_toolchain_error fact"
                        )));
                    }
                },
            })
        }
        _ => Err(AnalysisError::new(format!(
            "platform {label} has invalid exec_properties fact"
        ))),
    }
}

fn package_declares_source_label(
    package: &LoadedPackage,
    label: &CanonicalLabel,
    include_rule: impl Fn(usize) -> bool,
) -> bool {
    package.targets.iter().enumerate().any(|(index, target)| {
        include_rule(index)
            && match &target.kind {
                PackageTargetKind::StarlarkRule(rule) => rule.dependencies().contains(label),
                PackageTargetKind::Filegroup { srcs, .. } => {
                    if srcs.contains(label) {
                        return true;
                    }
                    if package.macro_origin_at(index).is_some()
                        || package
                            .macro_instances
                            .iter()
                            .any(|instance| instance.name.as_str() == label.target().as_str())
                    {
                        return false;
                    }
                    let mut found = false;
                    if let Some((_, data)) = package
                        .native_attributes_at(index)
                        .and_then(|attributes| attributes.get("data"))
                    {
                        data.value.visit_labels(&mut |candidate| {
                            found = found || candidate == label;
                        });
                    }
                    found
                }
                PackageTargetKind::LabelFlag(flag) => flag.default() == label,
                _ => false,
            }
    })
}

fn package_declares_ordinary_source_label(package: &LoadedPackage, label: &CanonicalLabel) -> bool {
    // Bazel 9.2 creates implicit input targets for exact same-package
    // dependencies of ordinary rules. A macro declaration with this name
    // suppresses that implicit target.
    package.runfiles_package().package() == label.package()
        && !package
            .macro_instances
            .iter()
            .any(|instance| instance.name.as_str() == label.target().as_str())
        && package_declares_source_label(package, label, |index| {
            package.macro_origin_at(index).is_none()
        })
}

fn require_root_delegating_reference(
    reference: &CanonicalLabel,
    role: &str,
) -> Result<(), AnalysisError> {
    if reference.package().repo().is_root() {
        Ok(())
    } else {
        Err(AnalysisError::new(format!(
            "external {role} reference is not supported: {reference}"
        )))
    }
}

async fn compute_configured_child(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: NormalizedAbsolutePath,
    label: CanonicalLabel,
    configuration: ConfigurationKey,
) -> RootAnalysisDriverValue {
    let key =
        match prepare_configured_node_analysis_driver(ctx, mode, workspace, label, configuration)
            .await
        {
            LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return root_analysis_driver_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(key))) => key,
        };
    match mode {
        ConfiguredAnalysisMode::Legacy => match ctx.compute(&key).await {
            Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
            Ok(LoadingPreparationOutcome::Complete(value)) => {
                LoadingPreparationOutcome::Complete(Ok(value))
            }
            Err(error) => root_analysis_driver_complete(Err(AnalysisError::new(format!(
                "computing configured child through DICE: {error}"
            )))),
        },
        ConfiguredAnalysisMode::Observed => {
            match ctx
                .compute(&ConfiguredNodeAnalysisObservationKey(key))
                .await
            {
                Ok(value) => value,
                Err(error) => root_analysis_driver_complete(Err(AnalysisError::new(format!(
                    "computing configured child through DICE: {error}"
                )))),
            }
        }
    }
}

async fn compute_configured_node_child(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: NormalizedAbsolutePath,
    node: ConfiguredNodeKey,
) -> RootAnalysisDriverValue {
    let key = match ConfiguredNodeAnalysisKey::new(workspace, node) {
        Ok(key) => key,
        Err(error) => return root_analysis_driver_complete(Err(error)),
    };
    match mode {
        ConfiguredAnalysisMode::Legacy => match ctx.compute(&key).await {
            Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
            Ok(LoadingPreparationOutcome::Complete(value)) => {
                LoadingPreparationOutcome::Complete(Ok(value))
            }
            Err(error) => root_analysis_driver_complete(Err(AnalysisError::message(format!(
                "computing configured transition delegate through DICE: {error}"
            )))),
        },
        ConfiguredAnalysisMode::Observed => {
            match ctx
                .compute(&ConfiguredNodeAnalysisObservationKey(key))
                .await
            {
                Ok(value) => value,
                Err(error) => root_analysis_driver_complete(Err(AnalysisError::message(format!(
                    "computing observed transition delegate through DICE: {error}"
                )))),
            }
        }
    }
}

async fn compute_actual_child(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: NormalizedAbsolutePath,
    requested: Arc<ConfiguredNodeResult>,
) -> RootAnalysisDriverValue {
    let actual = requested.actual_target();
    if requested.key() == actual {
        return LoadingPreparationOutcome::Complete(Ok(Arc::new(Ok(requested))));
    }
    compute_configured_node_child(ctx, mode, workspace, actual.clone()).await
}

async fn observed_configured_result(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    key: &ConfiguredTargetKey,
) -> AnalysisSemanticOutcome<Arc<ConfiguredNodeResult>> {
    let outcome = compute_configured_node_child(
        ctx,
        ConfiguredAnalysisMode::Observed,
        workspace.dupe(),
        ConfiguredNodeKey::configured(key.clone()),
    )
    .await;
    match outcome {
        LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
        LoadingPreparationOutcome::Complete(Err(error)) => {
            LoadingPreparationOutcome::Complete(Err(error))
        }
        LoadingPreparationOutcome::Complete(Ok(value)) => match value.as_ref() {
            Ok(result) => analysis_semantic_complete(Ok(result.dupe())),
            Err(error) => analysis_semantic_complete(Err(error.clone())),
        },
    }
}

async fn observed_actual_result(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    requested: Arc<ConfiguredNodeResult>,
) -> AnalysisSemanticOutcome<(ConfiguredTargetKey, Arc<ConfiguredNodeResult>)> {
    let Some(actual) = requested.actual_configured_target().cloned() else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "configured platform dependency has no actual configured target",
        )));
    };
    if requested.configured_target_key() == Some(&actual) {
        return analysis_semantic_complete(Ok((actual, requested)));
    }
    let result = analysis_value!(observed_configured_result(ctx, workspace, &actual).await);
    analysis_semantic_complete(Ok((actual, result)))
}

async fn compute_configured_constraint(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    requested: &ConfiguredTargetKey,
    selection: &ConfigurationKey,
) -> AnalysisSemanticOutcome<ConfiguredActionPlatformConstraint> {
    let value = analysis_value!(observed_configured_result(ctx, workspace, requested).await);
    let (actual_value, value) =
        analysis_value!(observed_actual_result(ctx, workspace, value).await);
    if value.kind() != &ConfiguredNodeKind::ConstraintValue {
        return analysis_semantic_complete(Err(AnalysisError::message(format!(
            "expected configured constraint value at {}",
            requested.label()
        ))));
    }
    let Some(setting_key) = value
        .edges()
        .first()
        .and_then(|edge| edge.configured_target())
        .cloned()
    else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "constraint value has no configured setting edge",
        )));
    };
    let setting = analysis_value!(observed_configured_result(ctx, workspace, &setting_key).await);
    let (actual_setting, setting) =
        analysis_value!(observed_actual_result(ctx, workspace, setting).await);
    if setting.kind() != &ConfiguredNodeKind::ConstraintSetting {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "constraint value references a non-constraint setting",
        )));
    }
    // Analysis stores the post-transition key. The action context carries
    // the same canonical labels under the configuration that selected them.
    analysis_semantic_complete(Ok(ConfiguredActionPlatformConstraint::new(
        actual_value.reconfigure(selection.clone(), true),
        actual_setting.reconfigure(selection.clone(), true),
    )
    .with_default_constraint_value(setting.constraint_setting_default().cloned())))
}

async fn compute_configured_platform(
    ctx: &mut DiceComputations<'_>,
    key: &ConfiguredPlatformKey,
) -> AnalysisSemanticOutcome<Arc<ConfiguredPlatform>> {
    let requested_result = analysis_value!(observed_configured_result(ctx, &key.0, &key.1).await);
    let (actual, platform) =
        analysis_value!(observed_actual_result(ctx, &key.0, requested_result).await);
    if key.1.configuration().kind() == ConfigurationKind::Exec {
        let normalized = match execution_configuration(ctx, key.1.configuration(), actual.label())
            .await
        {
            Ok(configuration) => ConfiguredTargetKey::new(actual.label().clone(), configuration),
            Err(error) => return analysis_semantic_complete(Err(error)),
        };
        if normalized != actual {
            let platform =
                analysis_value!(resolution_platform(ctx, key.0.dupe(), normalized).await);
            return analysis_semantic_complete(Ok(Arc::new(ConfiguredPlatform::new(
                key.1.clone(),
                platform.actual().clone(),
                platform.fact().clone(),
                platform.constraints().to_vec().into(),
            ))));
        }
    }
    if platform.kind() != &ConfiguredNodeKind::Platform || !platform.diagnostics().is_empty() {
        return analysis_semantic_complete(Err(AnalysisError::message(format!(
            "configured platform {} has invalid semantic shape",
            key.1.label()
        ))));
    }
    let Some(fact) = platform.platform_semantic_fact().cloned() else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "configured platform has no platform fact",
        )));
    };
    let mut settings = SmallSet::with_capacity(platform.edges().len());
    let mut constraints = Vec::with_capacity(platform.edges().len());
    for edge in platform.edges() {
        if !matches!(
            edge.kind(),
            crate::configured_target::ConfiguredEdgeKind::PlatformConstraint { .. }
        ) {
            return analysis_semantic_complete(Err(AnalysisError::message(
                "configured platform has a non-constraint edge",
            )));
        }
        let Some(value_key) = edge.configured_target().cloned() else {
            return analysis_semantic_complete(Err(AnalysisError::message(
                "configured platform constraint is not configured",
            )));
        };
        let constraint = analysis_value!(
            compute_configured_constraint(ctx, &key.0, &value_key, actual.configuration()).await
        );
        if !settings.insert(constraint.constraint_setting().clone()) {
            return analysis_semantic_complete(Err(AnalysisError::message(
                "configured platform has a duplicate actual constraint setting",
            )));
        }
        constraints.push(constraint);
    }
    analysis_semantic_complete(Ok(Arc::new(ConfiguredPlatform::new(
        key.1.clone(),
        actual,
        fact,
        constraints.into(),
    ))))
}

fn root_analysis_success_eq(left: &RootAnalysisKeyValue, right: &RootAnalysisKeyValue) -> bool {
    match (left, right) {
        (LoadingPreparationOutcome::Complete(left), LoadingPreparationOutcome::Complete(right)) => {
            match (left.as_ref(), right.as_ref()) {
                (Ok(left), Ok(right)) => left == right,
                _ => false,
            }
        }
        _ => false,
    }
}

fn root_analysis_is_success(value: &RootAnalysisKeyValue) -> bool {
    matches!(
        value,
        LoadingPreparationOutcome::Complete(result) if result.as_ref().is_ok()
    )
}

fn require_supported_canonical_configured_target(
    node: &ConfiguredNodeKey,
    target: Option<&slug_loading_v2::PackageTarget>,
) -> Result<(), AnalysisError> {
    if node.label().package().repo().is_root() {
        return Ok(());
    }
    let supported = matches!(
        (node, target),
        (
            ConfiguredNodeKey::Configured(_),
            Some(slug_loading_v2::PackageTarget {
                kind: PackageTargetKind::Alias { .. }
                    | PackageTargetKind::LabelFlag(_)
                    | PackageTargetKind::Filegroup { .. }
                    | PackageTargetKind::ConfigSetting { .. }
                    | PackageTargetKind::NativeToolchain(_),
                ..
            })
        )
    ) || matches!(
        (node, target),
        (
            ConfiguredNodeKey::Configured(_),
            Some(slug_loading_v2::PackageTarget {
                kind: PackageTargetKind::StarlarkRule(_),
                ..
            })
        )
    );
    let supported = supported
        || matches!(
            (node, target.map(|target| &target.kind)),
            (
                ConfiguredNodeKey::Null(_),
                Some(PackageTargetKind::ExportedFile | PackageTargetKind::PackageGroup { .. })
                    | None
            )
        );
    if supported {
        Ok(())
    } else {
        Err(AnalysisError::new(format!(
            "external repository configured target shape is not supported: {}",
            node.label()
        )))
    }
}

fn require_macro_namespace_compliance(
    package: &slug_loading_v2::LoadedPackage,
    target_index: Option<usize>,
    label: &CanonicalLabel,
) -> Result<(), AnalysisError> {
    let Some(macro_name) = target_index
        .and_then(|index| package.macro_origin_at(index))
        .and_then(|origin| origin.namespace_violation.as_deref())
    else {
        return Ok(());
    };
    Err(AnalysisError::message(format!(
        "Target {label} declared in symbolic macro '{macro_name}' violates macro naming rules and cannot be built. Name must be the same as the macro's name, or the macro's name followed by '_' (recommended), '-', or '.', and a non-empty string."
    )))
}

type PreparedToolchainOutcome = AnalysisSemanticOutcome<PreparedToolchain>;
type ConfiguredPackageValue = Arc<HostPackageInventory>;
type ConfiguredPackages = Vec<(PackageIdentifier, ConfiguredPackageValue)>;

#[derive(Debug, Clone)]
struct PreparedRegistrations {
    execution_platforms: Arc<[CanonicalLabel]>,
    toolchains: Arc<[CanonicalLabel]>,
}

struct RegistrationInputs {
    command_platforms: Arc<ModuleRegistrationExpansion>,
    module_platforms: Arc<ModuleRegistrationExpansion>,
    command_toolchains: Arc<ModuleRegistrationExpansion>,
    module_toolchains: Arc<ModuleRegistrationExpansion>,
}

impl RegistrationInputs {
    fn execution_platforms(&self) -> Result<Arc<[CanonicalLabel]>, AnalysisError> {
        merge_registration_labels(&self.command_platforms, &self.module_platforms)
    }

    fn materialize(self) -> Result<PreparedRegistrations, AnalysisError> {
        let execution_platforms = self.execution_platforms()?;
        let toolchains =
            merge_registration_labels(&self.command_toolchains, &self.module_toolchains)?;
        Ok(PreparedRegistrations {
            execution_platforms,
            toolchains,
        })
    }
}

fn toolchain_outcome(result: Result<PreparedToolchain, AnalysisError>) -> PreparedToolchainOutcome {
    analysis_semantic_complete(result)
}

enum RegistrationExpansionInput {
    Need(LoadingPreparationNeeds),
    OuterPath(ObservedPathFrontierError),
    OuterMessage(AnalysisError),
    Semantic(AnalysisError),
    Value(Arc<ModuleRegistrationExpansion>),
}

#[derive(Clone, Copy)]
enum RegistrationExpansionSource {
    Command,
    Module,
}

fn observed_registration_error(
    error: ModuleRegistrationExpansionObservationError,
) -> RegistrationExpansionInput {
    match error {
        ModuleRegistrationExpansionObservationError::Frontier(error) => {
            RegistrationExpansionInput::OuterPath(error)
        }
        error => RegistrationExpansionInput::OuterMessage(AnalysisError::new(error.to_string())),
    }
}

async fn compute_registration_expansion_input(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: NormalizedAbsolutePath,
    configuration: &slug_configuration_v2::SlugConfiguration,
    source: RegistrationExpansionSource,
    execution_platforms: bool,
    context: &str,
) -> RegistrationExpansionInput {
    match (mode, source) {
        (ConfiguredAnalysisMode::Legacy, RegistrationExpansionSource::Module) => {
            let key = if execution_platforms {
                ModuleRegistrationExpansionKey::execution_platforms(workspace)
            } else {
                ModuleRegistrationExpansionKey::toolchains(workspace)
            };
            match ctx.compute(&key).await {
                Ok(LoadingPreparationOutcome::Need(need)) => RegistrationExpansionInput::Need(need),
                Ok(LoadingPreparationOutcome::Complete(value)) => {
                    RegistrationExpansionInput::Value(value)
                }
                Err(error) => RegistrationExpansionInput::Semantic(AnalysisError::new(format!(
                    "{context}: {error}"
                ))),
            }
        }
        (ConfiguredAnalysisMode::Observed, RegistrationExpansionSource::Module) => {
            let key = if execution_platforms {
                ModuleRegistrationExpansionObservationKey::execution_platforms(workspace)
            } else {
                ModuleRegistrationExpansionObservationKey::toolchains(workspace)
            };
            match key.compute_semantic(ctx).await {
                Ok(LoadingPreparationOutcome::Need(need)) => RegistrationExpansionInput::Need(need),
                Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
                    observed_registration_error(error)
                }
                Ok(LoadingPreparationOutcome::Complete(Ok(value))) => {
                    RegistrationExpansionInput::Value(value)
                }
                Err(error) => RegistrationExpansionInput::Semantic(AnalysisError::new(format!(
                    "{context}: {error}"
                ))),
            }
        }
        (ConfiguredAnalysisMode::Legacy, RegistrationExpansionSource::Command) => {
            let key = if execution_platforms {
                CommandRegistrationExpansionKey::execution_platforms(
                    workspace,
                    configuration.dupe(),
                )
            } else {
                CommandRegistrationExpansionKey::toolchains(workspace, configuration.dupe())
            };
            match ctx.compute(&key).await {
                Ok(LoadingPreparationOutcome::Need(need)) => RegistrationExpansionInput::Need(need),
                Ok(LoadingPreparationOutcome::Complete(value)) => {
                    RegistrationExpansionInput::Value(value)
                }
                Err(error) => RegistrationExpansionInput::Semantic(AnalysisError::new(format!(
                    "{context}: {error}"
                ))),
            }
        }
        (ConfiguredAnalysisMode::Observed, RegistrationExpansionSource::Command) => {
            let key = if execution_platforms {
                CommandRegistrationExpansionObservationKey::execution_platforms(
                    workspace,
                    configuration.dupe(),
                )
            } else {
                CommandRegistrationExpansionObservationKey::toolchains(
                    workspace,
                    configuration.dupe(),
                )
            };
            match key.compute_semantic(ctx).await {
                Ok(LoadingPreparationOutcome::Need(need)) => RegistrationExpansionInput::Need(need),
                Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
                    observed_registration_error(error)
                }
                Ok(LoadingPreparationOutcome::Complete(Ok(value))) => {
                    RegistrationExpansionInput::Value(value)
                }
                Err(error) => RegistrationExpansionInput::Semantic(AnalysisError::new(format!(
                    "{context}: {error}"
                ))),
            }
        }
    }
}

fn merge_registration_labels(
    command: &ModuleRegistrationExpansion,
    module: &ModuleRegistrationExpansion,
) -> Result<Arc<[CanonicalLabel]>, AnalysisError> {
    command
        .merge_labels(module)
        .map_err(AnalysisError::from_registration)
}

async fn prepare_registrations(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
    has_toolchain_requirement: bool,
    has_local_declarations: bool,
) -> AnalysisSemanticOutcome<Option<PreparedRegistrations>> {
    if !has_toolchain_requirement && !has_local_declarations {
        return analysis_semantic_complete(Ok(None));
    }
    let inputs =
        analysis_value!(load_full_registration_inputs(ctx, mode, workspace, configuration).await);
    analysis_semantic_complete(inputs.materialize().map(Some))
}

async fn load_full_registration_inputs(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
) -> AnalysisSemanticOutcome<RegistrationInputs> {
    let Some(structural) = configuration.slug_configuration() else {
        return analysis_semantic_complete(Err(AnalysisError::new(
            "registration preparation requires a structural Slug configuration",
        )));
    };
    let command_execution_platforms = compute_registration_expansion_input(
        ctx,
        mode,
        workspace.dupe(),
        structural,
        RegistrationExpansionSource::Command,
        true,
        "loading command execution-platform registrations through DICE",
    )
    .await;
    let module_execution_platforms = compute_registration_expansion_input(
        ctx,
        mode,
        workspace.dupe(),
        structural,
        RegistrationExpansionSource::Module,
        true,
        "loading MODULE execution-platform registrations through DICE",
    )
    .await;
    let command_toolchains = compute_registration_expansion_input(
        ctx,
        mode,
        workspace.dupe(),
        structural,
        RegistrationExpansionSource::Command,
        false,
        "loading command toolchain registrations through DICE",
    )
    .await;
    let module_toolchains = compute_registration_expansion_input(
        ctx,
        mode,
        workspace.dupe(),
        structural,
        RegistrationExpansionSource::Module,
        false,
        "loading MODULE toolchain registrations through DICE",
    )
    .await;
    let mut values = [None, None, None, None];
    let mut needs: Option<LoadingPreparationNeeds> = None;
    let mut first_outer_path = None;
    let mut first_outer_message = None;
    let mut first_error = None;
    for (index, outcome) in [
        command_execution_platforms,
        module_execution_platforms,
        command_toolchains,
        module_toolchains,
    ]
    .into_iter()
    .enumerate()
    {
        match outcome {
            RegistrationExpansionInput::Need(need) => {
                needs = Some(needs.map_or(need.clone(), |current| {
                    current
                        .try_union(&need)
                        .expect("registration family Needs agree")
                }));
            }
            RegistrationExpansionInput::OuterPath(error)
                if first_outer_path.is_none() && first_outer_message.is_none() =>
            {
                first_outer_path = Some(error);
            }
            RegistrationExpansionInput::OuterMessage(error)
                if first_outer_path.is_none() && first_outer_message.is_none() =>
            {
                first_outer_message = Some(error);
            }
            RegistrationExpansionInput::OuterPath(_)
            | RegistrationExpansionInput::OuterMessage(_) => {}
            RegistrationExpansionInput::Semantic(error) if first_error.is_none() => {
                first_error = Some(error);
            }
            RegistrationExpansionInput::Semantic(_) => {}
            RegistrationExpansionInput::Value(value) => match value.labels_with_shared_error() {
                Ok(_) => values[index] = Some(value),
                Err(error) if first_error.is_none() => {
                    first_error = Some(AnalysisError::from_registration(error));
                }
                Err(_) => {}
            },
        }
    }
    if let Some(error) = first_outer_path {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(error) = first_outer_message {
        return analysis_semantic_complete(Err(error));
    }
    if let Some(need) = needs {
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = first_error {
        return analysis_semantic_complete(Err(error));
    }
    let [
        Some(command_execution_platforms),
        Some(module_execution_platforms),
        Some(command_toolchains),
        Some(module_toolchains),
    ] = values
    else {
        unreachable!("complete registration preparation retains all source/family values")
    };
    analysis_semantic_complete(Ok(RegistrationInputs {
        command_platforms: command_execution_platforms,
        module_platforms: module_execution_platforms,
        command_toolchains,
        module_toolchains,
    }))
}

fn local_toolchain_declarations(
    package: &LoadedPackage,
    rule_label: &CanonicalLabel,
) -> SmallSet<CanonicalLabel> {
    package
        .targets
        .iter()
        .filter_map(|target| match &target.kind {
            PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
                implementation,
                ..
            }) if implementation == rule_label => Some(
                rule_label.with_target(
                    TargetName::parse(&target.name)
                        .expect("loaded native toolchain name remains a target name"),
                ),
            ),
            _ => None,
        })
        .collect()
}

fn package_target<'a>(
    packages: &'a ConfiguredPackages,
    label: &CanonicalLabel,
) -> Result<&'a slug_loading_v2::PackageTarget, AnalysisError> {
    let package = packages
        .iter()
        .find(|(package, _)| configured_package_identity_matches(package, label))
        .ok_or_else(|| {
            AnalysisError::new(format!("toolchain label package was not loaded: {label}"))
        })?
        .1
        .loaded()
        .map_err(package_inventory_error)?;
    package
        .targets
        .iter()
        .find(|target| target.name == label.target().as_str())
        .ok_or_else(|| AnalysisError::new(format!("toolchain target was not found: {label}")))
}

fn configured_package_identity_matches(
    package: &PackageIdentifier,
    label: &CanonicalLabel,
) -> bool {
    package == label.package()
}

fn native_references(target: &slug_loading_v2::PackageTarget) -> Vec<CanonicalLabel> {
    match &target.kind {
        PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            exec_compatible_with,
            target_compatible_with,
            target_settings,
            ..
        }) => {
            // Bazel's implementation attribute is NODEP_LABEL: declarations
            // load before matching, implementations only after selection.
            let mut references = vec![toolchain_type.clone()];
            references.extend(exec_compatible_with.value().iter().cloned());
            references.extend(target_compatible_with.value().iter().cloned());
            references.extend(target_settings.value().selector_key_labels());
            references
        }
        PackageTargetKind::NativeToolchain(native) => native.semantic_references(),
        _ => Vec::new(),
    }
}

async fn compute_analysis_input(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    key: ConfiguredNodeAnalysisKey,
    context: &str,
) -> RootAnalysisDriverValue {
    match mode {
        ConfiguredAnalysisMode::Legacy => match ctx.compute(&key).await {
            Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
            Ok(LoadingPreparationOutcome::Complete(value)) => {
                LoadingPreparationOutcome::Complete(Ok(value))
            }
            Err(error) => root_analysis_driver_complete(Err(AnalysisError::new(format!(
                "{context}: {error}"
            )))),
        },
        ConfiguredAnalysisMode::Observed => {
            match ctx
                .compute(&ConfiguredNodeAnalysisObservationKey(key))
                .await
            {
                Ok(value) => value,
                Err(error) => root_analysis_driver_complete(Err(AnalysisError::new(format!(
                    "{context}: {error}"
                )))),
            }
        }
    }
}

async fn load_configured_native_packages(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    labels: &mut Vec<CanonicalLabel>,
) -> AnalysisSemanticOutcome<ConfiguredPackages> {
    let mut packages = Vec::new();
    let mut seen = labels.iter().cloned().collect::<SmallSet<_>>();
    loop {
        let packages_to_load = labels
            .iter()
            .map(|label| label.package().clone())
            .filter(|package| !packages.iter().any(|(loaded, _)| loaded == package))
            .collect::<SmallSet<_>>();
        if packages_to_load.is_empty() {
            let mut next = SmallSet::new();
            for label in labels.clone() {
                if let Ok(target) = package_target(&packages, &label) {
                    for reference in native_references(target) {
                        if seen.insert(reference.clone()) {
                            next.insert(reference.package().clone());
                            labels.push(reference);
                        }
                    }
                }
            }
            if next
                .iter()
                .all(|package| packages.iter().any(|(loaded, _)| loaded == package))
            {
                return analysis_semantic_complete(Ok(packages));
            }
        }
        let outcomes = ctx
            .compute_join(packages_to_load.into_iter(), |ctx, package| {
                Box::pin(async move {
                    let value = compute_configured_package_input(
                        ctx,
                        mode,
                        workspace.dupe(),
                        package.clone(),
                        "loading toolchain package through DICE",
                    )
                    .await;
                    (package, value)
                })
            })
            .await;
        let mut needs: Option<LoadingPreparationNeeds> = None;
        let mut first_outer = None;
        let mut first_error = None;
        for (package, outcome) in outcomes {
            match outcome {
                LoadingPreparationOutcome::Need(need) => {
                    needs = Some(needs.map_or(need.clone(), |current| {
                        current.try_union(&need).expect("root package Needs agree")
                    }));
                }
                LoadingPreparationOutcome::Complete(Err(error)) if first_outer.is_none() => {
                    first_outer = Some(error);
                }
                LoadingPreparationOutcome::Complete(Err(_)) => {}
                LoadingPreparationOutcome::Complete(Ok(Err(error))) if first_error.is_none() => {
                    first_error = Some(error);
                }
                LoadingPreparationOutcome::Complete(Ok(Err(_))) => {}
                LoadingPreparationOutcome::Complete(Ok(Ok(value))) => {
                    packages.push((package, value));
                }
            }
        }
        if let Some(error) = first_outer {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        if let Some(need) = needs {
            return LoadingPreparationOutcome::Need(need);
        }
        if let Some(error) = first_error {
            return analysis_semantic_complete(Err(error));
        }
    }
}

async fn prepare_toolchain_target_settings(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
    packages: &ConfiguredPackages,
    toolchains: &[CanonicalLabel],
) -> AnalysisSemanticOutcome<SmallMap<CanonicalLabel, bool>> {
    let selector_labels = toolchains
        .iter()
        .filter_map(|label| package_target(packages, label).ok())
        .filter_map(|target| match &target.kind {
            PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
                target_settings,
                ..
            }) => Some(target_settings.value()),
            _ => None,
        })
        .flat_map(CoercedAttributeValue::selector_key_labels)
        .collect::<SmallSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let selector_conditions = match prepare_configured_attribute_conditions(
        ctx,
        mode,
        workspace,
        configuration,
        selector_labels,
        false,
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
        LoadingPreparationOutcome::Complete(Err(error)) => {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            return analysis_semantic_complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(conditions))) => conditions,
    };

    let mut resolved = Vec::with_capacity(toolchains.len());
    let mut selected_labels = SmallSet::new();
    for label in toolchains {
        let target = match package_target(packages, label) {
            Ok(target) => target,
            Err(error) => return analysis_semantic_complete(Err(error)),
        };
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            target_settings,
            ..
        }) = &target.kind
        else {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "registered toolchain is not toolchain: {label}"
            ))));
        };
        let value = match resolve_configured_attribute(
            target_settings.value(),
            &selector_conditions.values,
        ) {
            Ok(value) => value,
            Err(error) => {
                return analysis_semantic_complete(Err(AnalysisError::message(format!(
                    "resolving target_settings for {label}: {error}"
                ))));
            }
        };
        let CoercedAttributeValue::LabelList(settings) = value else {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "toolchain target_settings did not resolve to a label list: {label}"
            ))));
        };
        selected_labels.extend(settings.iter().map(Arc::as_ref).cloned());
        resolved.push((label.clone(), settings));
    }

    let selected_conditions = match prepare_configured_attribute_conditions(
        ctx,
        mode,
        workspace,
        configuration,
        selected_labels
            .into_iter()
            .filter(|label| {
                !selector_conditions
                    .values
                    .iter()
                    .any(|condition| &condition.label == label)
            })
            .collect(),
        false,
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
        LoadingPreparationOutcome::Complete(Err(error)) => {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            return analysis_semantic_complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(conditions))) => conditions,
    };
    analysis_semantic_complete(Ok(resolved
        .into_iter()
        .map(|(label, settings)| {
            let eligible = settings.iter().all(|setting| {
                selector_conditions
                    .values
                    .iter()
                    .chain(&selected_conditions.values)
                    .find(|condition| &condition.label == setting.as_ref())
                    .is_some_and(|condition| condition.matches)
            });
            (label, eligible)
        })
        .collect()))
}

// Bazel's native CPU setting is canonical and does not use an apparent
// repository mapping. The resolved platform already supplies actual values.
fn target_platform_cpu(platform: &ConfiguredPlatform) -> CompactString {
    platform
        .constraints()
        .iter()
        .find(|constraint| {
            let setting = constraint.constraint_setting().label();
            setting.package().repo().as_str() == "platforms"
                && setting.package().package().as_str() == "cpu"
                && setting.target().as_str() == "cpu"
        })
        .map(|constraint| {
            CompactString::new(constraint.constraint_value().label().target().as_str())
        })
        .unwrap_or_default()
}

async fn prepare_selected_toolchain_context(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    owner: &ConfiguredTargetKey,
    group: &NormalizedExecGroupRow,
    resolution: &ConfiguredToolchainResolution,
    target_default_exec_properties: &BTreeMap<String, String>,
) -> PreparedToolchainOutcome {
    let execution_platform = resolution.execution_platform().actual().clone();
    let toolchain_execution_platform = Arc::new(execution_platform.label().clone());
    if execution_platform.configuration().kind() != ConfigurationKind::Exec {
        return toolchain_outcome(Err(AnalysisError::message(
            "selected toolchain implementation requires exec configuration",
        )));
    }
    let inputs = resolution
        .rows()
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            row.implementation().map(|implementation| {
                let key = ConfiguredNodeAnalysisKey::new(
                    workspace.dupe(),
                    ConfiguredTargetKey::new(implementation.clone(), owner.configuration().clone())
                        .with_toolchain_execution_platform(toolchain_execution_platform.clone()),
                )
                .expect("selected implementation retains the owner's structural configuration");
                (index, key)
            })
        })
        .collect::<Vec<_>>();

    let outcomes = if inputs.is_empty() {
        Vec::new()
    } else {
        ctx.compute_join(inputs, |ctx, (index, key)| {
            Box::pin(async move {
                (
                    index,
                    compute_analysis_input(
                        ctx,
                        mode,
                        key,
                        "analyzing selected toolchain through DICE",
                    )
                    .await,
                )
            })
        })
        .await
    };

    let mut all_need: Option<LoadingPreparationNeeds> = None;
    let mut first_outer = None;
    let mut first_error = None;
    let mut computed = SmallMap::with_capacity(outcomes.len());
    for (index, outcome) in outcomes {
        match outcome {
            LoadingPreparationOutcome::Need(need) => {
                all_need = Some(match all_need {
                    Some(current) => current.try_union(&need).unwrap_or_else(|error| {
                        panic!(
                            "selected toolchain Needs must be structurally compatible: {error:?}"
                        )
                    }),
                    None => need,
                });
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                if first_outer.is_none() {
                    first_outer = Some(error);
                }
            }
            LoadingPreparationOutcome::Complete(Ok(value)) => match value.as_ref() {
                Ok(result) => {
                    computed.insert(index, result.dupe());
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error.clone());
                    }
                }
            },
        }
    }
    if let Some(need) = all_need {
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = first_outer {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(error) = first_error {
        return toolchain_outcome(Err(error));
    }

    let mut rows = Vec::with_capacity(resolution.rows().len());
    let mut runfiles_packages = Vec::with_capacity(computed.len());
    for (index, row) in resolution.rows().iter().enumerate() {
        let selected = match (row.declaration(), row.implementation()) {
            (None, None) => None,
            (Some(declaration), Some(implementation)) => {
                let result = computed
                    .get(&index)
                    .expect("selected toolchain result remains ordered");
                runfiles_packages.push(RunfilesPackageClosureRow::from_result(result));
                if !matches!(
                    result.kind(),
                    ConfiguredNodeKind::Rule | ConfiguredNodeKind::Alias
                ) {
                    return toolchain_outcome(Err(AnalysisError::message(format!(
                        "selected toolchain implementation is not a Starlark rule: {implementation}"
                    ))));
                }
                let Some(info) = result.providers().toolchain_info().cloned() else {
                    return toolchain_outcome(Err(AnalysisError::message(format!(
                        "selected toolchain implementation does not provide ToolchainInfo: {implementation}"
                    ))));
                };
                let requested_implementation =
                    ConfiguredTargetKey::new(implementation.clone(), owner.configuration().clone())
                        .with_toolchain_execution_platform(toolchain_execution_platform.clone());
                let actual_implementation = result
                    .actual_configured_target()
                    .cloned()
                    .ok_or_else(|| {
                        AnalysisError::message(format!(
                            "selected toolchain implementation has no configured identity: {implementation}"
                        ))
                    });
                let actual_implementation = match actual_implementation {
                    Ok(actual) => actual,
                    Err(error) => return toolchain_outcome(Err(error)),
                };
                Some(
                    ConfiguredToolchainSelection::new(
                        declaration.clone(),
                        requested_implementation,
                        actual_implementation,
                        info,
                    )
                    .with_template_variable_info(
                        result.providers().template_variable_info().cloned(),
                    ),
                )
            }
            _ => unreachable!("resolution validates declaration and implementation selection"),
        };
        rows.push(ConfiguredToolchainContextRow::new(
            row.requested().clone(),
            row.actual().clone(),
            row.mandatory(),
            selected,
        ));
    }
    let toolchain = if rows.is_empty() {
        None
    } else {
        match ConfiguredActionToolchainContext::new(execution_platform.clone(), rows) {
            Ok(toolchain) => Some(Arc::new(toolchain)),
            Err(error) => return toolchain_outcome(Err(AnalysisError::message(error))),
        }
    };
    let action_context = ConfiguredActionOwnerContext::new(
        owner.clone(),
        group.identity().clone(),
        execution_platform,
        resolution.execution_platform().fact().clone(),
        target_default_exec_properties,
        group.target_exec_properties(),
        resolution.execution_platform().constraints().to_vec(),
        toolchain,
        ConfiguredActionAspectProvenance::Absent,
    )
    .map(Arc::new)
    .map_err(AnalysisError::message);
    toolchain_outcome(action_context.map(|action_context| PreparedToolchain {
        action_context,
        target_platform: resolution.target_platform().dupe(),
        runfiles_packages: runfiles_packages.into(),
    }))
}

async fn configured_toolchain_resolution_input(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    key: ConfiguredToolchainResolutionKey,
) -> AnalysisSemanticOutcome<Arc<ConfiguredToolchainResolution>> {
    match mode {
        ConfiguredAnalysisMode::Legacy => match ctx.compute(&key).await {
            Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
            Ok(LoadingPreparationOutcome::Complete(value)) => {
                analysis_semantic_complete(value.as_ref().clone())
            }
            Err(error) => analysis_semantic_complete(Err(AnalysisError::message(format!(
                "computing configured toolchain resolution through DICE: {error}"
            )))),
        },
        ConfiguredAnalysisMode::Observed => match ctx
            .compute(&ConfiguredToolchainResolutionObservationKey(key))
            .await
        {
            Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
            Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
                LoadingPreparationOutcome::Complete(Err(error))
            }
            Ok(LoadingPreparationOutcome::Complete(Ok(value))) => {
                analysis_semantic_complete(value.as_ref().clone())
            }
            Err(error) => analysis_semantic_complete(Err(AnalysisError::message(format!(
                "computing observed configured toolchain resolution through DICE: {error}"
            )))),
        },
    }
}

async fn prepare_exec_group_contexts(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    owner: &ConfiguredTargetKey,
    normalized: &NormalizedExecGroupCollection,
    resolutions: &[Arc<ConfiguredToolchainResolution>],
) -> AnalysisSemanticOutcome<Vec<PreparedToolchain>> {
    let target_default = normalized.target_default_exec_properties().clone();
    let inputs = normalized
        .rows()
        .iter()
        .cloned()
        .zip(resolutions.iter().cloned())
        .enumerate()
        .collect::<Vec<_>>();
    let outcomes = ctx
        .compute_join(inputs, |ctx, (index, (group, resolution))| {
            let workspace = workspace.dupe();
            let owner = owner.clone();
            let target_default = target_default.clone();
            Box::pin(async move {
                (
                    index,
                    prepare_selected_toolchain_context(
                        ctx,
                        mode,
                        &workspace,
                        &owner,
                        &group,
                        &resolution,
                        &target_default,
                    )
                    .await,
                )
            })
        })
        .await;
    let mut all_need: Option<LoadingPreparationNeeds> = None;
    let mut first_outer = None;
    let mut first_error = None;
    let mut prepared = vec![None; normalized.rows().len()];
    for (index, outcome) in outcomes {
        match outcome {
            LoadingPreparationOutcome::Need(need) => {
                all_need = Some(match all_need {
                    Some(current) => current
                        .try_union(&need)
                        .expect("execution-group context Needs agree"),
                    None => need,
                });
            }
            LoadingPreparationOutcome::Complete(Err(error)) if first_outer.is_none() => {
                first_outer = Some(error);
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) if first_error.is_none() => {
                first_error = Some(error);
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => prepared[index] = Some(value),
            _ => {}
        }
    }
    if let Some(error) = first_outer {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(need) = all_need {
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = first_error {
        return analysis_semantic_complete(Err(error));
    }
    analysis_semantic_complete(Ok(prepared
        .into_iter()
        .map(|value| value.expect("every execution-group context completed"))
        .collect()))
}

fn resolution_success_eq(
    left: &ConfiguredToolchainResolutionOutcome,
    right: &ConfiguredToolchainResolutionOutcome,
) -> bool {
    matches!(
        (left, right),
        (
            LoadingPreparationOutcome::Complete(left),
            LoadingPreparationOutcome::Complete(right),
        ) if matches!((left.as_ref(), right.as_ref()), (Ok(left), Ok(right)) if left == right)
    )
}

fn resolution_is_success(value: &ConfiguredToolchainResolutionOutcome) -> bool {
    matches!(value, LoadingPreparationOutcome::Complete(value) if value.as_ref().is_ok())
}

async fn resolution_platform(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    key: ConfiguredTargetKey,
) -> AnalysisSemanticOutcome<Arc<ConfiguredPlatform>> {
    let key = match ConfiguredPlatformKey::new(workspace, key) {
        Ok(key) => key,
        Err(error) => return analysis_semantic_complete(Err(error)),
    };
    match ctx.compute(&key).await {
        Ok(LoadingPreparationOutcome::Need(need)) => LoadingPreparationOutcome::Need(need),
        Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
            LoadingPreparationOutcome::Complete(Err(error))
        }
        Ok(LoadingPreparationOutcome::Complete(Ok(value))) => analysis_semantic_complete(
            value
                .as_ref()
                .as_ref()
                .map(|value| value.dupe())
                .map_err(|error| error.clone()),
        ),
        Err(error) => analysis_semantic_complete(Err(AnalysisError::message(format!(
            "computing configured execution platform through DICE: {error}"
        )))),
    }
}

async fn prepare_execution_platform_registrations(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
) -> AnalysisSemanticOutcome<Arc<[CanonicalLabel]>> {
    let Some(structural) = configuration.slug_configuration() else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "execution-platform registration requires a structural Slug configuration",
        )));
    };
    let command = compute_registration_expansion_input(
        ctx,
        mode,
        workspace.dupe(),
        structural,
        RegistrationExpansionSource::Command,
        true,
        "loading command execution-platform registrations through DICE",
    )
    .await;
    let module = compute_registration_expansion_input(
        ctx,
        mode,
        workspace.dupe(),
        structural,
        RegistrationExpansionSource::Module,
        true,
        "loading MODULE execution-platform registrations through DICE",
    )
    .await;
    let mut need = None;
    let mut outer = None;
    let mut outer_message = None;
    let mut semantic = None;
    let mut values = [None, None];
    for (index, value) in [command, module].into_iter().enumerate() {
        match value {
            RegistrationExpansionInput::Need(value) => {
                need = Some(
                    need.map_or(value.clone(), |current: LoadingPreparationNeeds| {
                        current.try_union(&value).expect("registration Needs agree")
                    }),
                );
            }
            RegistrationExpansionInput::OuterPath(error) if outer.is_none() => outer = Some(error),
            RegistrationExpansionInput::OuterMessage(error) if outer_message.is_none() => {
                outer_message = Some(error)
            }
            RegistrationExpansionInput::Semantic(error) if semantic.is_none() => {
                semantic = Some(error)
            }
            RegistrationExpansionInput::Value(value) => match value.labels_with_shared_error() {
                Ok(_) => values[index] = Some(value),
                Err(error) if semantic.is_none() => {
                    semantic = Some(AnalysisError::from_registration(error))
                }
                Err(_) => {}
            },
            _ => {}
        }
    }
    if let Some(error) = outer {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(error) = outer_message {
        return analysis_semantic_complete(Err(error));
    }
    if let Some(need) = need {
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = semantic {
        return analysis_semantic_complete(Err(error));
    }
    let [Some(command), Some(module)] = values else {
        unreachable!("complete execution-platform registration retains both sources")
    };
    analysis_semantic_complete(merge_registration_labels(&command, &module))
}

async fn configured_candidate_execution_platforms(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
    has_requirements: bool,
    has_local_declarations: bool,
) -> AnalysisSemanticOutcome<Vec<ConfiguredTargetKey>> {
    #[cfg(feature = "native-probe-observer")]
    toolchain_resolution_probe::candidate_preparation_entered();
    let labels = if has_requirements || has_local_declarations {
        let inputs = match load_full_registration_inputs(ctx, mode, workspace, configuration).await
        {
            LoadingPreparationOutcome::Need(need) => {
                #[cfg(feature = "native-probe-observer")]
                toolchain_resolution_probe::returned_need(
                    toolchain_resolution_probe::NeedStage::CandidateFullRegistrations,
                );
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(inputs))) => inputs,
        };
        // Full candidate preparation still validates every registration family.
        // Only the full resolver needs the merged toolchain labels.
        match inputs.execution_platforms() {
            Ok(labels) => {
                #[cfg(feature = "native-probe-observer")]
                toolchain_resolution_probe::candidate_toolchain_rows(
                    inputs
                        .command_toolchains
                        .labels()
                        .unwrap()
                        .len()
                        .saturating_add(inputs.module_toolchains.labels().unwrap().len()),
                );
                labels
            }
            Err(error) => return analysis_semantic_complete(Err(error)),
        }
    } else {
        match prepare_execution_platform_registrations(ctx, mode, workspace, configuration).await {
            LoadingPreparationOutcome::Need(need) => {
                #[cfg(feature = "native-probe-observer")]
                toolchain_resolution_probe::returned_need(
                    toolchain_resolution_probe::NeedStage::CandidateExecutionOnlyRegistrations,
                );
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
        }
    };
    let structural = configuration
        .slug_configuration()
        .expect("candidate preparation validates structural configuration");
    let host = match structural.host_platform_label() {
        Some(label) => label,
        None => {
            return analysis_semantic_complete(Err(AnalysisError::message(
                "configuration has no canonical host platform",
            )));
        }
    };
    let mut candidates = Vec::with_capacity(labels.len() + 1);
    let mut seen = SmallSet::with_capacity(labels.len() + 1);
    for (index, label) in labels.iter().chain(std::iter::once(&host)).enumerate() {
        let exec = match execution_configuration(ctx, configuration, label).await {
            Ok(value) => value,
            Err(error) => return analysis_semantic_complete(Err(error)),
        };
        let platform = analysis_value!(
            resolution_platform(
                ctx,
                workspace.dupe(),
                ConfiguredTargetKey::new(label.clone(), exec)
            )
            .await
        );
        if !seen.insert(platform.actual().clone()) {
            if index == labels.len() {
                continue;
            }
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "registered execution platforms converge on actual platform {}",
                platform.actual()
            ))));
        }
        candidates.push(platform.actual().clone());
    }
    analysis_semantic_complete(Ok(candidates))
}

async fn actual_toolchain_target(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    requested: ConfiguredTargetKey,
) -> AnalysisSemanticOutcome<(ConfiguredTargetKey, Arc<ConfiguredNodeResult>)> {
    let requested_result =
        analysis_value!(observed_configured_result(ctx, workspace, &requested).await);
    observed_actual_result(ctx, workspace, requested_result).await
}

fn platform_has_actual_constraint(
    platform: &ConfiguredPlatform,
    constraint: &ConfiguredActionPlatformConstraint,
) -> bool {
    platform.has_constraint_value(
        constraint.constraint_setting().label(),
        constraint.constraint_value().label(),
        constraint.default_constraint_value(),
    )
}

fn platform_satisfies_platform_constraints(
    platform: &ConfiguredPlatform,
    required: &ConfiguredPlatform,
) -> bool {
    required
        .constraints()
        .iter()
        .all(|constraint| platform_has_actual_constraint(platform, constraint))
}

fn platform_satisfies_constraint_labels(
    platform: &ConfiguredPlatform,
    labels: &[CanonicalLabel],
    constraints: &SmallMap<CanonicalLabel, ConfiguredActionPlatformConstraint>,
) -> bool {
    labels.iter().all(|label| {
        platform_has_actual_constraint(
            platform,
            constraints
                .get(label)
                .expect("requested execution constraints were prepared"),
        )
    })
}

async fn prepared_toolchain_constraints(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    configuration: &ConfigurationKey,
    labels: SmallSet<CanonicalLabel>,
) -> AnalysisSemanticOutcome<SmallMap<CanonicalLabel, ConfiguredActionPlatformConstraint>> {
    let mut resolved = SmallMap::with_capacity(labels.len());
    for label in labels {
        let requested = ConfiguredTargetKey::new(label.clone(), configuration.clone());
        let value = analysis_value!(
            compute_configured_constraint(ctx, workspace, &requested, configuration).await
        );
        resolved.insert(label, value);
    }
    analysis_semantic_complete(Ok(resolved))
}

async fn compute_configured_toolchain_resolution(
    ctx: &mut DiceComputations<'_>,
    mode: ConfiguredAnalysisMode,
    key: &ConfiguredToolchainResolutionKey,
) -> AnalysisSemanticOutcome<Arc<ConfiguredToolchainResolution>> {
    #[cfg(feature = "native-probe-observer")]
    toolchain_resolution_probe::entered();
    macro_rules! toolchain_value {
        ($stage:ident, $outcome:expr) => {{
            #[cfg(feature = "native-probe-observer")]
            {
                let outcome = $outcome;
                if matches!(&outcome, LoadingPreparationOutcome::Need(_)) {
                    toolchain_resolution_probe::returned_need(
                        toolchain_resolution_probe::NeedStage::$stage,
                    );
                }
                analysis_value!(outcome)
            }
            #[cfg(not(feature = "native-probe-observer"))]
            {
                analysis_value!($outcome)
            }
        }};
    }
    let target_platform_key =
        ConfiguredTargetPlatformKey::new(key.workspace.dupe(), key.configuration.clone())
            .expect("resolution key validates a structural analysis configuration");
    let target_platform = match ctx.compute(&target_platform_key).await {
        Ok(LoadingPreparationOutcome::Need(need)) => {
            #[cfg(feature = "native-probe-observer")]
            toolchain_resolution_probe::returned_need(
                toolchain_resolution_probe::NeedStage::TargetPlatform,
            );
            return LoadingPreparationOutcome::Need(need);
        }
        Ok(LoadingPreparationOutcome::Complete(Err(error))) => {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        Ok(LoadingPreparationOutcome::Complete(Ok(value))) => match value.as_ref() {
            Ok(value) => value.dupe(),
            Err(error) => return analysis_semantic_complete(Err(error.clone())),
        },
        Err(error) => {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "computing configured target platform through DICE: {error}"
            ))));
        }
    };

    let registrations = if key.requirements.is_empty() {
        match prepare_execution_platform_registrations(
            ctx,
            mode,
            &key.workspace,
            &key.configuration,
        )
        .await
        {
            LoadingPreparationOutcome::Need(need) => {
                #[cfg(feature = "native-probe-observer")]
                toolchain_resolution_probe::returned_need(
                    toolchain_resolution_probe::NeedStage::ExecutionPlatformRegistrations,
                );
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(labels))) => (labels, Arc::from([])),
        }
    } else {
        match prepare_registrations(ctx, mode, &key.workspace, &key.configuration, true, false)
            .await
        {
            LoadingPreparationOutcome::Need(need) => {
                #[cfg(feature = "native-probe-observer")]
                toolchain_resolution_probe::returned_need(
                    toolchain_resolution_probe::NeedStage::FullRegistrations,
                );
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(Some(value)))) => {
                (value.execution_platforms, value.toolchains)
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(None))) => {
                unreachable!("required resolution prepares registrations")
            }
        }
    };
    let structural = key
        .configuration
        .slug_configuration()
        .expect("resolution key validates structural configuration");
    let host = match structural.host_platform_label() {
        Some(label) => label,
        None => {
            return analysis_semantic_complete(Err(AnalysisError::message(
                "configuration has no canonical host platform",
            )));
        }
    };
    let mut candidate_labels = registrations.0.to_vec();
    candidate_labels.push(host);
    let candidate_outcomes = ctx
        .compute_join(candidate_labels.iter().cloned(), |ctx, label| {
            let workspace = key.workspace.dupe();
            let configuration = key.configuration.clone();
            Box::pin(async move {
                let value = match execution_configuration(ctx, &configuration, &label).await {
                    Ok(configuration) => {
                        resolution_platform(
                            ctx,
                            workspace,
                            ConfiguredTargetKey::new(label.clone(), configuration),
                        )
                        .await
                    }
                    Err(error) => analysis_semantic_complete(Err(error)),
                };
                (label, value)
            })
        })
        .await;
    let mut platforms = Vec::with_capacity(candidate_outcomes.len());
    let mut resolved_host_platform = None;
    let mut seen = SmallMap::with_capacity(candidate_outcomes.len());
    let mut need = None;
    let mut outer = None;
    let mut semantic = None;
    for (index, (label, value)) in candidate_outcomes.into_iter().enumerate() {
        match value {
            LoadingPreparationOutcome::Need(value) => {
                need = Some(
                    need.map_or(value.clone(), |current: LoadingPreparationNeeds| {
                        current.try_union(&value).expect("platform Needs agree")
                    }),
                )
            }
            LoadingPreparationOutcome::Complete(Err(error)) if outer.is_none() => {
                outer = Some(error)
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) if semantic.is_none() => {
                semantic = Some(error)
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(platform))) => {
                if index + 1 == candidate_labels.len() {
                    resolved_host_platform = Some(platform.dupe());
                }
                if let Some(previous) = seen.get(platform.actual()) {
                    if index + 1 == candidate_labels.len() {
                        continue;
                    }
                    if semantic.is_none() {
                        semantic = Some(AnalysisError::message(format!(
                            "registered execution platforms {previous} and {label} resolve to the same actual platform {}",
                            platform.actual()
                        )));
                    }
                    continue;
                }
                seen.insert(platform.actual().clone(), label);
                platforms.push(platform);
            }
            _ => {}
        }
    }
    if let Some(error) = outer {
        return LoadingPreparationOutcome::Complete(Err(error));
    }
    if let Some(need) = need {
        #[cfg(feature = "native-probe-observer")]
        toolchain_resolution_probe::returned_need(
            toolchain_resolution_probe::NeedStage::CandidatePlatforms,
        );
        return LoadingPreparationOutcome::Need(need);
    }
    if let Some(error) = semantic {
        return analysis_semantic_complete(Err(error));
    }
    let mut requested_constraint_labels = SmallSet::new();
    requested_constraint_labels.extend(key.exec_compatible_with.iter().cloned());
    let requested_constraints = match prepared_toolchain_constraints(
        ctx,
        &key.workspace,
        &key.configuration,
        requested_constraint_labels,
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => {
            #[cfg(feature = "native-probe-observer")]
            toolchain_resolution_probe::returned_need(
                toolchain_resolution_probe::NeedStage::RequestedConstraints,
            );
            return LoadingPreparationOutcome::Need(need);
        }
        LoadingPreparationOutcome::Complete(Err(error)) => {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            return analysis_semantic_complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
    };
    platforms.retain(|platform| {
        platform_satisfies_constraint_labels(
            platform,
            &key.exec_compatible_with,
            &requested_constraints,
        )
    });
    resolved_host_platform = resolved_host_platform.filter(|platform| {
        platform_satisfies_constraint_labels(
            platform,
            &key.exec_compatible_with,
            &requested_constraints,
        )
    });
    let known_preferred_execution_platform = match key.toolchain_execution_platform() {
        Some(preference) => {
            if target_platform.actual().label() == preference.as_ref() {
                let configuration =
                    match execution_configuration(ctx, &key.configuration, preference).await {
                        Ok(configuration) => configuration,
                        Err(error) => return analysis_semantic_complete(Err(error)),
                    };
                match resolution_platform(
                    ctx,
                    key.workspace.dupe(),
                    ConfiguredTargetKey::new((**preference).clone(), configuration),
                )
                .await
                {
                    LoadingPreparationOutcome::Need(need) => {
                        #[cfg(feature = "native-probe-observer")]
                        toolchain_resolution_probe::returned_need(
                            toolchain_resolution_probe::NeedStage::PreferredPlatform,
                        );
                        return LoadingPreparationOutcome::Need(need);
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        return LoadingPreparationOutcome::Complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                        return analysis_semantic_complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Ok(platform))) => {
                        platform_satisfies_constraint_labels(
                            &platform,
                            &key.exec_compatible_with,
                            &requested_constraints,
                        )
                        .then_some(platform)
                    }
                }
            } else if resolved_host_platform
                .as_ref()
                .is_some_and(|platform| platform.actual().label() == preference.as_ref())
            {
                resolved_host_platform
            } else if let Some(platform) = platforms
                .iter()
                .find(|platform| platform.requested().label() == preference.as_ref())
            {
                Some(platform.dupe())
            } else {
                None
            }
        }
        None => None,
    };
    let known_preferred_execution_platform_key = known_preferred_execution_platform
        .as_ref()
        .map(|platform| platform.actual().clone());
    let Some(selected_empty) = platforms
        .first()
        .cloned()
        .or_else(|| known_preferred_execution_platform.clone())
    else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "no execution platform satisfies execution-group constraints",
        )));
    };
    if key.requirements.is_empty() {
        return analysis_semantic_complete(Ok(Arc::new(ConfiguredToolchainResolution::new(
            target_platform,
            known_preferred_execution_platform.unwrap_or(selected_empty),
            known_preferred_execution_platform_key,
            Arc::from([]),
        ))));
    }

    let mut labels = registrations.1.to_vec();
    labels.extend(
        key.requirements
            .iter()
            .map(|requirement| requirement.label().clone()),
    );
    let _packages =
        match load_configured_native_packages(ctx, mode, &key.workspace, &mut labels).await {
            LoadingPreparationOutcome::Need(need) => {
                #[cfg(feature = "native-probe-observer")]
                toolchain_resolution_probe::returned_need(
                    toolchain_resolution_probe::NeedStage::InitialPackageClosure,
                );
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
        };
    let mut actual_requirements = Vec::with_capacity(key.requirements.len());
    for requirement in key.requirements.iter() {
        let requested =
            ConfiguredTargetKey::new(requirement.label().clone(), key.configuration.clone());
        let (actual, value) = toolchain_value!(
            RequiredTypes,
            actual_toolchain_target(ctx, &key.workspace, requested.clone()).await
        );
        if value.kind() != &ConfiguredNodeKind::ToolchainType {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "required toolchain type is not toolchain_type: {}",
                requirement.label()
            ))));
        }
        actual_requirements.push((requested, actual, requirement.mandatory()));
    }
    let mut declarations = Vec::with_capacity(registrations.1.len());
    for declaration in registrations.1.iter() {
        let requested = ConfiguredTargetKey::new(declaration.clone(), key.configuration.clone());
        let (actual, value) = toolchain_value!(
            DeclarationTargets,
            actual_toolchain_target(ctx, &key.workspace, requested).await
        );
        if value.kind() != &ConfiguredNodeKind::ToolchainDeclaration {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "registered toolchain is not toolchain: {declaration}"
            ))));
        }
        declarations.push(actual.label().clone());
    }
    let mut declaration_labels = declarations.clone();
    let packages =
        match load_configured_native_packages(ctx, mode, &key.workspace, &mut declaration_labels)
            .await
        {
            LoadingPreparationOutcome::Need(need) => {
                #[cfg(feature = "native-probe-observer")]
                toolchain_resolution_probe::returned_need(
                    toolchain_resolution_probe::NeedStage::ActualDeclarationPackageClosure,
                );
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return analysis_semantic_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
        };
    let mut declaration_types = SmallMap::with_capacity(declarations.len());
    for declaration in &declarations {
        let target = match package_target(&packages, declaration) {
            Ok(target) => target,
            Err(error) => return analysis_semantic_complete(Err(error)),
        };
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            toolchain_type,
            ..
        }) = &target.kind
        else {
            unreachable!("checked declaration remains native toolchain");
        };
        let type_key = ConfiguredTargetKey::new(toolchain_type.clone(), key.configuration.clone());
        let (actual_type, value) = toolchain_value!(
            DeclarationTypes,
            actual_toolchain_target(ctx, &key.workspace, type_key).await
        );
        if value.kind() != &ConfiguredNodeKind::ToolchainType {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "registered toolchain has non-toolchain type: {declaration}"
            ))));
        }
        declaration_types.insert(declaration.clone(), actual_type);
    }
    let target_settings = match prepare_toolchain_target_settings(
        ctx,
        mode,
        &key.workspace,
        &key.configuration,
        &packages,
        &declarations,
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => {
            #[cfg(feature = "native-probe-observer")]
            toolchain_resolution_probe::returned_need(
                toolchain_resolution_probe::NeedStage::TargetSettings,
            );
            return LoadingPreparationOutcome::Need(need);
        }
        LoadingPreparationOutcome::Complete(Err(error)) => {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            return analysis_semantic_complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
    };
    let mut constraint_labels = SmallSet::new();
    for declaration in &declarations {
        let target = match package_target(&packages, declaration) {
            Ok(target) => target,
            Err(error) => return analysis_semantic_complete(Err(error)),
        };
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            exec_compatible_with,
            target_compatible_with,
            ..
        }) = &target.kind
        else {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "registered toolchain is not toolchain: {declaration}"
            ))));
        };
        constraint_labels.extend(exec_compatible_with.value().iter().cloned());
        constraint_labels.extend(target_compatible_with.value().iter().cloned());
    }
    let constraints = match prepared_toolchain_constraints(
        ctx,
        &key.workspace,
        &key.configuration,
        constraint_labels,
    )
    .await
    {
        LoadingPreparationOutcome::Need(need) => {
            #[cfg(feature = "native-probe-observer")]
            toolchain_resolution_probe::returned_need(
                toolchain_resolution_probe::NeedStage::DeclarationConstraints,
            );
            return LoadingPreparationOutcome::Need(need);
        }
        LoadingPreparationOutcome::Complete(Err(error)) => {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
            return analysis_semantic_complete(Err(error));
        }
        LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
    };
    for declaration in &declarations {
        let target = match package_target(&packages, declaration) {
            Ok(target) => target,
            Err(error) => return analysis_semantic_complete(Err(error)),
        };
        let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
            exec_compatible_with,
            target_compatible_with,
            use_target_platform_constraints,
            ..
        }) = &target.kind
        else {
            unreachable!("checked declaration remains native toolchain");
        };
        if *use_target_platform_constraints.value()
            && (!exec_compatible_with.value().is_empty()
                || !target_compatible_with.value().is_empty())
        {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "toolchain cannot combine use_target_platform_constraints with explicit execution or target constraints: {declaration}"
            ))));
        }
        for (name, values) in [
            ("execution", exec_compatible_with.value()),
            ("target", target_compatible_with.value()),
        ] {
            let mut settings = SmallSet::with_capacity(values.len());
            for value in values.iter() {
                let setting = constraints
                    .get(value)
                    .expect("all declaration constraints were prepared")
                    .constraint_setting()
                    .label()
                    .clone();
                if !settings.insert(setting) {
                    return analysis_semantic_complete(Err(AnalysisError::message(format!(
                        "toolchain has duplicate {name} constraint setting: {declaration}"
                    ))));
                }
            }
        }
    }
    let mut groups: SmallMap<ConfiguredTargetKey, (bool, Option<CanonicalLabel>)> = SmallMap::new();
    for (_, actual, mandatory) in &actual_requirements {
        let group = groups.entry(actual.clone()).or_insert((false, None));
        group.0 |= *mandatory;
    }
    let mut eligible = groups
        .keys()
        .cloned()
        .map(|actual| (actual, false))
        .collect::<SmallMap<_, _>>();
    let preferred_is_candidate =
        known_preferred_execution_platform
            .as_ref()
            .is_some_and(|preferred| {
                platforms
                    .iter()
                    .any(|platform| platform.actual() == preferred.actual())
            });
    let outside_optional_preference = !preferred_is_candidate
        && known_preferred_execution_platform.is_some()
        && groups.values().all(|(mandatory, _)| !mandatory);
    let mut selected = if outside_optional_preference {
        Some((
            known_preferred_execution_platform
                .clone()
                .expect("checked preferred platform"),
            0,
            groups.clone(),
        ))
    } else {
        None
    };
    for platform in &platforms {
        if outside_optional_preference {
            continue;
        }
        let mut selected_groups = groups.clone();
        let mut coverage = 0usize;
        for (actual_type, group) in selected_groups.iter_mut() {
            for declaration in &declarations {
                let target = match package_target(&packages, declaration) {
                    Ok(target) => target,
                    Err(error) => return analysis_semantic_complete(Err(error)),
                };
                let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
                    exec_compatible_with,
                    target_compatible_with,
                    use_target_platform_constraints,
                    ..
                }) = &target.kind
                else {
                    continue;
                };
                if declaration_types.get(declaration) != Some(actual_type)
                    || target_settings.get(declaration) != Some(&true)
                {
                    continue;
                }
                let execution_matches = if *use_target_platform_constraints.value() {
                    platform_satisfies_platform_constraints(platform, &target_platform)
                } else {
                    exec_compatible_with.value().iter().all(|value| {
                        platform_has_actual_constraint(
                            platform,
                            constraints
                                .get(value)
                                .expect("all declaration constraints were prepared"),
                        )
                    })
                };
                if !execution_matches {
                    continue;
                }
                if !*use_target_platform_constraints.value()
                    && !target_compatible_with.value().iter().all(|value| {
                        platform_has_actual_constraint(
                            target_platform.as_ref(),
                            constraints
                                .get(value)
                                .expect("all declaration constraints were prepared"),
                        )
                    })
                {
                    continue;
                }
                *eligible
                    .get_mut(actual_type)
                    .expect("selected group remains eligible map key") = true;
                group.1 = Some(declaration.clone());
                coverage += 1;
                break;
            }
        }
        if selected_groups
            .values()
            .any(|(mandatory, declaration)| *mandatory && declaration.is_none())
        {
            continue;
        }
        if known_preferred_execution_platform
            .as_ref()
            .is_some_and(|preference| platform.actual() == preference.actual())
        {
            selected = Some((platform.clone(), coverage, selected_groups));
            break;
        }
        if selected
            .as_ref()
            .is_none_or(|(_, best, _)| coverage > *best)
        {
            selected = Some((platform.clone(), coverage, selected_groups));
        }
    }
    for (actual, (mandatory, _)) in groups.iter() {
        if *mandatory && !eligible.get(actual).copied().unwrap_or(false) {
            return analysis_semantic_complete(Err(AnalysisError::message(format!(
                "no compatible toolchain was registered for {actual}"
            ))));
        }
    }
    let Some((execution_platform, _, selections)) = selected else {
        return analysis_semantic_complete(Err(AnalysisError::message(
            "no common execution platform satisfies mandatory toolchain types",
        )));
    };
    let rows = actual_requirements
        .into_iter()
        .map(|(requested, actual, mandatory)| {
            let declaration = selections
                .get(&actual)
                .expect("every requirement has a group")
                .1
                .clone();
            let implementation = declaration.as_ref().map(|declaration| {
                let target = package_target(&packages, declaration)
                    .expect("selected declaration remains in loaded packages");
                let PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
                    implementation,
                    ..
                }) = &target.kind
                else {
                    unreachable!("selected declaration remains a native toolchain")
                };
                implementation.clone()
            });
            ConfiguredToolchainResolutionRow::new(
                requested,
                actual,
                mandatory,
                declaration,
                implementation,
            )
        })
        .collect::<Vec<_>>()
        .into();
    analysis_semantic_complete(Ok(Arc::new(ConfiguredToolchainResolution::new(
        target_platform,
        execution_platform,
        known_preferred_execution_platform_key,
        rows,
    ))))
}

#[async_trait]
impl Key for ConfiguredToolchainResolutionKey {
    type Value = ConfiguredToolchainResolutionOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        match compute_configured_toolchain_resolution(ctx, ConfiguredAnalysisMode::Legacy, self)
            .await
        {
            LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                panic!("legacy configured toolchain resolution produced frontier error: {error}")
            }
            LoadingPreparationOutcome::Complete(Ok(value)) => {
                LoadingPreparationOutcome::Complete(Arc::new(value))
            }
        }
    }

    fn equality(left: &Self::Value, right: &Self::Value) -> bool {
        resolution_success_eq(left, right)
    }
    fn validity(value: &Self::Value) -> bool {
        resolution_is_success(value)
    }
}

#[async_trait]
impl Key for ConfiguredToolchainResolutionObservationKey {
    type Value = ObservedConfiguredToolchainResolutionOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        match compute_configured_toolchain_resolution(
            ctx,
            ConfiguredAnalysisMode::Observed,
            &self.0,
        )
        .await
        {
            LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                LoadingPreparationOutcome::Complete(Err(error))
            }
            LoadingPreparationOutcome::Complete(Ok(value)) => {
                LoadingPreparationOutcome::Complete(Ok(Arc::new(value)))
            }
        }
    }

    fn equality(left: &Self::Value, right: &Self::Value) -> bool {
        match (left, right) {
            (
                LoadingPreparationOutcome::Complete(Err(left)),
                LoadingPreparationOutcome::Complete(Err(right)),
            ) => left == right,
            (
                LoadingPreparationOutcome::Complete(Ok(left)),
                LoadingPreparationOutcome::Complete(Ok(right)),
            ) => matches!((left.as_ref(), right.as_ref()), (Ok(left), Ok(right)) if left == right),
            _ => false,
        }
    }

    fn validity(value: &Self::Value) -> bool {
        match value {
            LoadingPreparationOutcome::Complete(Err(_)) => true,
            LoadingPreparationOutcome::Complete(Ok(value)) => value.as_ref().is_ok(),
            LoadingPreparationOutcome::Need(_) => false,
        }
    }
}

impl fmt::Display for ConfiguredToolchainResolutionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "configured-toolchain-resolution:{}", self.configuration)
    }
}

impl fmt::Display for ConfiguredToolchainResolutionObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runfiles_metadata(package: &str) -> Arc<slug_build_api_v2::RunfilesPackageMetadata> {
        Arc::new(slug_build_api_v2::RunfilesPackageMetadata::new(
            PackageIdentifier::parse_bazel_package_identifier(package).unwrap(),
            Arc::new(slug_build_api_v2::RunfilesRepositoryMapping::new(
                Arc::from([]),
                None,
            )),
        ))
    }

    fn configured_key(label: &str) -> ConfiguredNodeKey {
        ConfiguredNodeKey::configured(ConfiguredTargetKey::new(
            CanonicalLabel::parse(label).unwrap(),
            ConfigurationKey::target("collector").unwrap(),
        ))
    }

    #[test]
    fn runfiles_collector_orders_deduplicates_and_keeps_dense_children() {
        let child_a = slug_build_api_v2::RunfilesPackageDepset::from_direct(
            slug_build_api_v2::DepsetOrder::Default,
            vec![
                runfiles_metadata("//child_a/one"),
                runfiles_metadata("//child_a/two"),
            ],
        )
        .unwrap();
        let child_z = slug_build_api_v2::RunfilesPackageDepset::from_direct(
            slug_build_api_v2::DepsetOrder::Default,
            vec![
                runfiles_metadata("//child_z/one"),
                runfiles_metadata("//child_z/two"),
            ],
        )
        .unwrap();
        let key_a = configured_key("@@//a:target");
        let key_z = configured_key("@@//z:target");
        let edges = vec![
            crate::ConfiguredEdge::new(
                key_z.clone(),
                crate::ConfiguredEdgeKind::Attribute {
                    attribute: CompactString::new("deps"),
                    index: 1,
                    hidden: false,
                    dependency: ConfiguredAttributeDependency::Target,
                },
            ),
            crate::ConfiguredEdge::new(
                key_a.clone(),
                crate::ConfiguredEdgeKind::Attribute {
                    attribute: CompactString::new("deps"),
                    index: 0,
                    hidden: false,
                    dependency: ConfiguredAttributeDependency::Target,
                },
            ),
        ];
        let mut collector = RunfilesPackageCollector::default();
        collector.add_direct(runfiles_metadata("//direct_z"));
        collector.add_direct(runfiles_metadata("//direct_a"));
        collector.add_direct(runfiles_metadata("//direct_a"));
        collector.add_configured(RunfilesPackageClosureRow::new(key_z, child_z.clone()));
        collector.add_configured(RunfilesPackageClosureRow::new(key_a.clone(), child_a));
        collector.add_configured(RunfilesPackageClosureRow::new(key_a, child_z));

        let error = collector.finish(&edges).unwrap_err();
        assert!(error.contains("inconsistent package closures"));

        let mut collector = RunfilesPackageCollector::default();
        collector.add_direct(runfiles_metadata("//direct_z"));
        collector.add_direct(runfiles_metadata("//direct_a"));
        collector.add_direct(runfiles_metadata("//direct_a"));
        collector.add_configured(RunfilesPackageClosureRow::new(
            configured_key("@@//a:target"),
            slug_build_api_v2::RunfilesPackageDepset::from_direct(
                slug_build_api_v2::DepsetOrder::Default,
                vec![
                    runfiles_metadata("//child_a/one"),
                    runfiles_metadata("//child_a/two"),
                ],
            )
            .unwrap(),
        ));
        collector.add_configured(RunfilesPackageClosureRow::new(
            configured_key("@@//a:target"),
            slug_build_api_v2::RunfilesPackageDepset::from_direct(
                slug_build_api_v2::DepsetOrder::Default,
                vec![
                    runfiles_metadata("//child_a/one"),
                    runfiles_metadata("//child_a/two"),
                ],
            )
            .unwrap(),
        ));
        collector.add_configured(RunfilesPackageClosureRow::new(
            configured_key("@@//z:target"),
            slug_build_api_v2::RunfilesPackageDepset::from_direct(
                slug_build_api_v2::DepsetOrder::Default,
                vec![
                    runfiles_metadata("//child_z/one"),
                    runfiles_metadata("//child_z/two"),
                ],
            )
            .unwrap(),
        ));
        let closure = collector.finish(&edges).unwrap();
        assert_eq!(
            closure
                .successors()
                .map(|successor| match successor {
                    slug_build_api_v2::DepsetSuccessor::Direct(package) => {
                        format!("direct:{}", package.package())
                    }
                    slug_build_api_v2::DepsetSuccessor::Transitive(packages) =>
                        format!("child:{}", packages.to_list()[0].package()),
                })
                .collect::<Vec<_>>(),
            [
                "child:@@//child_a/one",
                "child:@@//child_z/one",
                "direct:@@//direct_a",
                "direct:@@//direct_z",
            ]
        );
        assert_eq!(
            closure
                .to_list()
                .into_iter()
                .map(|package| package.package().to_string())
                .collect::<Vec<_>>(),
            [
                "@@//child_a/one",
                "@@//child_a/two",
                "@@//child_z/one",
                "@@//child_z/two",
                "@@//direct_a",
                "@@//direct_z",
            ]
        );
        assert_eq!(closure.storage_stats().external_depsets, 2);
    }

    #[test]
    fn runfiles_collector_requires_contributing_edges_but_excludes_candidates() {
        let target = configured_key("@@//dep:target");
        let contributing = crate::ConfiguredEdge::new(
            target.clone(),
            crate::ConfiguredEdgeKind::AliasActual { rule_class: None },
        );
        let mut collector = RunfilesPackageCollector::default();
        collector.add_direct(runfiles_metadata("//owner"));
        assert!(
            collector
                .finish(&[contributing])
                .unwrap_err()
                .contains("has no runfiles")
        );

        let candidate = crate::ConfiguredEdge::new(
            target,
            crate::ConfiguredEdgeKind::CandidateExecutionPlatform { index: 0 },
        );
        let mut collector = RunfilesPackageCollector::default();
        collector.add_direct(runfiles_metadata("//owner"));
        assert_eq!(collector.finish(&[candidate]).unwrap().to_list().len(), 1);
    }

    #[test]
    fn absent_legacy_starlark_option_removal_preserves_configuration() {
        let retained = CanonicalLabel::parse("@@//:retained").unwrap();
        let configuration = ConfigurationKey::target("legacy-checksum-with-owned-storage")
            .unwrap()
            .with_starlark_option(StarlarkOption::string(
                retained,
                "value",
                crate::key::StarlarkOptionScope::Default,
            ));
        let missing = CanonicalLabel::parse("@@//:missing").unwrap();
        let retained_before = configuration
            .starlark_options()
            .iter()
            .next()
            .expect("fixture carries one retained option")
            as *const StarlarkOption;

        let unchanged = configuration.without_starlark_option(&missing);

        assert_eq!(unchanged, configuration);
        assert!(unchanged.starlark_option(&missing).is_none());
        let retained_after = unchanged
            .starlark_options()
            .iter()
            .next()
            .expect("unchanged configuration retains the fixture option")
            as *const StarlarkOption;
        assert_eq!(retained_after, retained_before);
    }

    #[test]
    fn configured_package_identity_distinguishes_same_paths_across_repositories() {
        let root = CanonicalLabel::parse("@@//collision:value").unwrap();
        let external = CanonicalLabel::parse("@@external//collision:value").unwrap();
        assert_eq!(root.package().package(), external.package().package());
        assert!(configured_package_identity_matches(root.package(), &root));
        assert!(!configured_package_identity_matches(
            root.package(),
            &external
        ));
        assert!(!configured_package_identity_matches(
            external.package(),
            &root
        ));
    }

    #[test]
    fn external_delegating_references_are_rejected_before_null_node_projection() {
        let root = CanonicalLabel::parse("@@//visibility:group").unwrap();
        let external = CanonicalLabel::parse("@@external//visibility:group").unwrap();

        assert!(require_root_delegating_reference(&root, "declaring visibility").is_ok());
        for role in ["declaring visibility"] {
            let error = require_root_delegating_reference(&external, role).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("external {role} reference is not supported: {external}")
            );
        }
    }

    #[test]
    fn completed_analysis_error_is_invalid_and_not_equal_to_itself() {
        let error = root_analysis_complete(Err(AnalysisError::new("analysis failed")));

        assert!(!<ConfiguredNodeAnalysisKey as Key>::validity(&error));
        assert!(!<ConfiguredNodeAnalysisKey as Key>::equality(
            &error, &error
        ));
    }

    #[test]
    fn observed_outer_is_complete_while_semantic_error_stays_invalid() {
        let semantic_arc = Arc::new(Err(AnalysisError::new("analysis failed")));
        let semantic: RootAnalysisDriverValue =
            LoadingPreparationOutcome::Complete(Ok(semantic_arc.dupe()));
        assert!(!ConfiguredNodeAnalysisObservationKey::validity(&semantic));
        assert!(!ConfiguredNodeAnalysisObservationKey::equality(
            &semantic, &semantic
        ));
        let LoadingPreparationOutcome::Complete(projected) =
            project_legacy_analysis(semantic.clone())
        else {
            unreachable!()
        };
        assert!(Arc::ptr_eq(&semantic_arc, &projected));
        let demand = slug_workspace_v2::PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new("/outer").unwrap(),
            slug_workspace_v2::PathObservationOperation::Lstat,
        );
        let outer: RootAnalysisDriverValue =
            LoadingPreparationOutcome::Complete(Err(ObservedPathFrontierError::from(
                slug_workspace_v2::PathObservationEpochError::DuplicateDemand(demand),
            )));
        assert!(ConfiguredNodeAnalysisObservationKey::validity(&outer));
        assert!(ConfiguredNodeAnalysisObservationKey::equality(
            &outer, &outer
        ));
    }
}

#[async_trait]
impl Key for ConfiguredNodeAnalysisKey {
    type Value = RootAnalysisKeyValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = self
            .compute_inner(
                ctx,
                ConfiguredAnalysisMode::Legacy,
                capture_events,
                &mut event_batch,
            )
            .await;
        if capture_events && matches!(value, LoadingPreparationOutcome::Complete(Ok(_))) {
            ctx.store_evaluation_data(event_batch.unwrap_or_else(EventBatch::empty))
                .expect("ConfiguredNodeAnalysisKey stores exactly one local event batch");
        }
        project_legacy_analysis(value)
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        root_analysis_success_eq(x, y)
    }

    fn validity(value: &Self::Value) -> bool {
        root_analysis_is_success(value)
    }
}

#[async_trait]
impl Key for ConfiguredNodeAnalysisObservationKey {
    type Value = RootAnalysisDriverValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = self
            .0
            .compute_inner(
                ctx,
                ConfiguredAnalysisMode::Observed,
                capture_events,
                &mut event_batch,
            )
            .await;
        if capture_events && matches!(value, LoadingPreparationOutcome::Complete(Ok(_))) {
            ctx.store_evaluation_data(event_batch.unwrap_or_else(EventBatch::empty))
                .expect(
                    "ConfiguredNodeAnalysisObservationKey stores exactly one local event batch",
                );
        }
        value
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        match (x, y) {
            (
                LoadingPreparationOutcome::Complete(Err(left)),
                LoadingPreparationOutcome::Complete(Err(right)),
            ) => left == right,
            (
                LoadingPreparationOutcome::Complete(Ok(left)),
                LoadingPreparationOutcome::Complete(Ok(right)),
            ) => match (left.as_ref(), right.as_ref()) {
                (Ok(left), Ok(right)) => left == right,
                _ => false,
            },
            _ => false,
        }
    }

    fn validity(value: &Self::Value) -> bool {
        match value {
            LoadingPreparationOutcome::Complete(Err(_)) => true,
            LoadingPreparationOutcome::Complete(Ok(result)) => result.as_ref().is_ok(),
            LoadingPreparationOutcome::Need(_) => false,
        }
    }
}

impl ConfiguredNodeAnalysisKey {
    async fn compute_inner(
        &self,
        ctx: &mut DiceComputations<'_>,
        mode: ConfiguredAnalysisMode,
        capture_events: bool,
        event_batch: &mut Option<EventBatch>,
    ) -> RootAnalysisDriverValue {
        let node = &self.node;
        let label = node.label();
        let package_inventory = match compute_configured_package_input(
            ctx,
            mode,
            self.workspace.dupe(),
            label.package().clone(),
            "loading package through DICE",
        )
        .await
        {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return root_analysis_driver_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
        };
        let package = match package_inventory.loaded() {
            Ok(package) => package,
            Err(error) => {
                return root_analysis_driver_complete(Err(package_inventory_error(error)));
            }
        };
        let located_target = package
            .targets
            .iter()
            .enumerate()
            .find(|(_, target)| target.name == label.target().as_str());
        let target_index = located_target.map(|(index, _)| index);
        let target = located_target.map(|(_, target)| target);
        if let Err(error) = require_macro_namespace_compliance(package, target_index, label) {
            return root_analysis_driver_complete(Err(error));
        }
        if let Err(error) = require_supported_canonical_configured_target(node, target) {
            return root_analysis_driver_complete(Err(error));
        }
        let target_kind = target.map(|target| &target.kind);
        if let Some(requested) = node.configured_target() {
            let constraint = matches!(
                target_kind,
                Some(PackageTargetKind::NativeToolchain(
                    NativeToolchainTarget::ConstraintSetting { .. }
                        | NativeToolchainTarget::ConstraintValue { .. }
                ))
            );
            let kind = requested.configuration().kind();
            if constraint && matches!(kind, ConfigurationKind::Target | ConfigurationKind::Exec) {
                let configuration = ConfigurationKey::from_slug(
                    slug_configuration_v2::SlugConfiguration::no_config(),
                );
                // These native rules never resolve an execution platform.
                let actual = requested.reconfigure(configuration, true);
                return compute_configured_node_child(
                    ctx,
                    mode,
                    self.workspace.dupe(),
                    actual.into(),
                )
                .await;
            }
            if kind == ConfigurationKind::NoConfig
                && !constraint
                && !matches!(
                    target_kind,
                    Some(PackageTargetKind::Alias {
                        actual: slug_loading_v2::package::AliasActual::Visible(
                            CoercedAttributeValue::Label(_)
                        ),
                    })
                )
            {
                return root_analysis_driver_complete(Err(AnalysisError::message(format!(
                    "no-config analysis requires a native constraint or a literal alias: {label}"
                ))));
            }
        }
        let implementation = match (&self.node, target_kind) {
            (ConfiguredNodeKey::Null(_), source_kind)
                if matches!(source_kind, Some(PackageTargetKind::ExportedFile))
                    || (source_kind.is_none()
                        && package_declares_source_label(package, label, |_| true)) =>
            {
                let resolved = match source_file::resolve_source_input(
                    ctx,
                    mode,
                    &self.workspace,
                    label,
                )
                .await
                {
                    LoadingPreparationOutcome::Need(need) => {
                        return LoadingPreparationOutcome::Need(need);
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        return LoadingPreparationOutcome::Complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                        return root_analysis_driver_complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Ok(resolved))) => resolved,
                };
                match resolved {
                    source_file::SourceFileState::RegularFile => {
                        let target = ctx
                            .global_data()
                            .get::<slug_identity_v2::SourceTargetNames>()
                            .ok()
                            .and_then(|names| {
                                names.share_in_package(label.target(), label.package())
                            })
                            .unwrap_or_else(|| label.target().clone());
                        let mut source = label.with_target(target);
                        source.share_package_backing(package.runfiles_package().package());
                        let ordinals = ctx
                            .global_data()
                            .get::<slug_build_api_v2::SourceArtifactOrdinals>()
                            .ok();
                        return root_analysis_driver_complete(native_configured_result(
                            package,
                            self.node.clone(),
                            ConfiguredNodeKind::SourceFile,
                            file_target_providers(
                                DefaultInfo::from_source_file_target(source, ordinals),
                                None,
                            ),
                            None,
                            Vec::new(),
                            &[],
                            &[],
                        ));
                    }
                    source_file::SourceFileState::Missing => {
                        return root_analysis_driver_complete(Err(
                            AnalysisError::target_not_found(
                                label.clone(),
                                package.build_file.clone(),
                            ),
                        ));
                    }
                    source_file::SourceFileState::Unsupported(kind) => {
                        return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                            "source file {label} has unsupported filesystem kind {:?}",
                            kind
                        ))));
                    }
                }
            }
            (ConfiguredNodeKey::Null(_), None) => {
                return root_analysis_driver_complete(Err(AnalysisError::target_not_found(
                    label.clone(),
                    package.build_file.clone(),
                )));
            }
            (
                ConfiguredNodeKey::Null(_),
                Some(PackageTargetKind::PackageGroup { includes, contents }),
            ) => {
                let inputs = includes
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(index, label)| {
                        ConfiguredNodeAnalysisKey::new(
                            self.workspace.dupe(),
                            ConfiguredNodeKey::null(label),
                        )
                        .map(|key| (index, key))
                    })
                    .collect::<Result<Vec<_>, _>>();
                let inputs = match inputs {
                    Ok(inputs) => inputs,
                    Err(error) => return root_analysis_driver_complete(Err(error)),
                };
                let cycle_guard = ctx.cycle_guard::<ConfiguredAnalysisCycleGuard>();
                let child_future = ctx.compute_join(inputs, |ctx, (index, key)| {
                    Box::pin(async move {
                        (
                            index,
                            compute_analysis_input(
                                ctx,
                                mode,
                                key,
                                "analyzing package-group include through DICE",
                            )
                            .await,
                        )
                    })
                });
                let outcomes = match cycle_guard {
                    Ok(Some(guard)) => match guard.guard_this(child_future).await {
                        Ok(outcomes) => outcomes,
                        Err(cycle) => {
                            return root_analysis_driver_complete(Err(AnalysisError::message(
                                cycle.to_string(),
                            )));
                        }
                    },
                    Ok(None) => child_future.await,
                    Err(error) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(
                            format!("reading configured-analysis cycle guard: {error}"),
                        )));
                    }
                };
                let mut children = Vec::with_capacity(outcomes.len());
                for (_, outcome) in outcomes {
                    children.push(root_value!(outcome));
                }
                let providers = match crate::package_specification::providers(
                    contents,
                    label.package().repo(),
                    &children,
                ) {
                    Ok(providers) => providers,
                    Err(error) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(error)));
                    }
                };
                let edges = children
                    .iter()
                    .enumerate()
                    .map(|(index, child)| {
                        crate::configured_target::ConfiguredEdge::new(
                            child.key().clone(),
                            crate::configured_target::ConfiguredEdgeKind::PackageGroupInclude {
                                index: u32::try_from(index)
                                    .expect("package-group include index fits u32"),
                            },
                        )
                    })
                    .collect();
                return root_analysis_driver_complete(native_configured_result(
                    package,
                    self.node.clone(),
                    ConfiguredNodeKind::PackageGroup,
                    providers,
                    None,
                    edges,
                    &children,
                    &[],
                ));
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::ConfigSetting { declaration }),
            ) if matches!(
                configured_target.configuration().kind(),
                ConfigurationKind::Target | ConfigurationKind::Exec
            ) =>
            {
                let inputs = declaration
                    .flag_values()
                    .value()
                    .iter()
                    .enumerate()
                    .map(|(index, (label, _))| {
                        (index, CompactString::new("flag_values"), label.clone())
                    })
                    .chain(
                        declaration
                            .constraint_values()
                            .value()
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(|(index, label)| {
                                (index, CompactString::new("constraint_values"), label)
                            }),
                    )
                    .collect::<Vec<_>>();
                let cycle_guard = ctx.cycle_guard::<ConfiguredAnalysisCycleGuard>();
                let child_future = ctx.compute_join(inputs, |ctx, (index, attribute, label)| {
                    let configuration = configured_target.configuration().clone();
                    Box::pin(async move {
                        let child = compute_configured_child(
                            ctx,
                            mode,
                            self.workspace.dupe(),
                            label,
                            configuration,
                        )
                        .await;
                        (index, attribute, child)
                    })
                });
                let outcomes = match cycle_guard {
                    Ok(Some(guard)) => match guard.guard_this(child_future).await {
                        Ok(outcomes) => outcomes,
                        Err(cycle) => {
                            return root_analysis_driver_complete(Err(AnalysisError::message(
                                cycle.to_string(),
                            )));
                        }
                    },
                    Ok(None) => child_future.await,
                    Err(error) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(
                            format!("reading configured-analysis cycle guard: {error}"),
                        )));
                    }
                };
                let mut edges = Vec::with_capacity(outcomes.len());
                let mut children = Vec::with_capacity(outcomes.len());
                for (index, attribute, outcome) in outcomes {
                    let child = root_value!(outcome);
                    edges.push(crate::configured_target::ConfiguredEdge::new(
                        child.key().clone(),
                        crate::configured_target::ConfiguredEdgeKind::Attribute {
                            attribute,
                            index: u32::try_from(index)
                                .expect("config_setting dependency index fits u32"),
                            hidden: false,
                            dependency: ConfiguredAttributeDependency::Target,
                        },
                    ));
                    children.push(child);
                }
                return root_analysis_driver_complete(native_configured_result(
                    package,
                    self.node.clone(),
                    ConfiguredNodeKind::ConfigSetting,
                    native_empty_providers(),
                    target.and_then(|target| target.rule_capability()).cloned(),
                    edges,
                    &children,
                    &[],
                ));
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::NativeToolchain(
                    NativeToolchainTarget::ConstraintSetting {
                        default_constraint_value,
                    },
                )),
            ) if configured_target.configuration().kind() == ConfigurationKind::NoConfig => {
                if target_index
                    .and_then(|index| package.native_attributes_at(index))
                    .and_then(|attrs| attrs.get("refines_constraint_value"))
                    .is_some_and(|(_, attr)| !matches!(attr.value, CoercedAttributeValue::None))
                {
                    return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                        "constraint setting refines_constraint_value is unsupported: {label}"
                    ))));
                }
                if let Some(default) = default_constraint_value {
                    if default.package() != label.package() {
                        return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                            "constraint setting default {default} must be in the same package as {label}"
                        ))));
                    }
                    if !package
                        .targets
                        .iter()
                        .any(|candidate| candidate.name.as_str() == default.target().as_str())
                    {
                        return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                            "constraint setting default {default} does not exist"
                        ))));
                    }
                }
                return root_analysis_driver_complete(
                    native_configured_result(
                        package,
                        self.node.clone(),
                        ConfiguredNodeKind::ConstraintSetting,
                        native_empty_providers(),
                        target.and_then(|target| target.rule_capability()).cloned(),
                        Vec::new(),
                        &[],
                        &[],
                    )
                    .map(|result| match default_constraint_value {
                        Some(default) => {
                            result.with_constraint_setting_default(Arc::new(default.clone()))
                        }
                        None => result,
                    }),
                );
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::NativeToolchain(NativeToolchainTarget::ConstraintValue {
                    constraint_setting,
                })),
            ) if configured_target.configuration().kind() == ConfigurationKind::NoConfig => {
                let child = root_value!(
                    compute_configured_child(
                        ctx,
                        mode,
                        self.workspace.dupe(),
                        constraint_setting.clone(),
                        configured_target.configuration().clone(),
                    )
                    .await
                );
                let actual = root_value!(
                    compute_actual_child(ctx, mode, self.workspace.dupe(), child.dupe(),).await
                );
                if actual.kind() != &ConfiguredNodeKind::ConstraintSetting {
                    return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                        "constraint value {label} references a non-constraint setting {constraint_setting}"
                    ))));
                }
                let edges = vec![crate::configured_target::ConfiguredEdge::new(
                    child.key().clone(),
                    crate::configured_target::ConfiguredEdgeKind::ConstraintSetting,
                )];
                let providers = slug_build_api_v2::ProviderCollection::from_values(
                    vec![ProviderValue::ConstraintValueInfo(
                        slug_build_api_v2::ConstraintValueInfo::new(
                            label.clone(),
                            actual.key().label().clone(),
                            actual.constraint_setting_default().cloned(),
                        ),
                    )],
                    false,
                )
                .expect("a native constraint value supplies one typed provider");
                return root_analysis_driver_complete(native_configured_result(
                    package,
                    self.node.clone(),
                    ConfiguredNodeKind::ConstraintValue,
                    providers,
                    target.and_then(|target| target.rule_capability()).cloned(),
                    edges,
                    &[child],
                    &[],
                ));
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::NativeToolchain(NativeToolchainTarget::Platform {
                    constraint_values,
                })),
            ) if matches!(
                configured_target.configuration().kind(),
                ConfigurationKind::Target | ConfigurationKind::Exec
            ) =>
            {
                let fact = match platform_semantic_fact(package, label.target().as_str(), label) {
                    Ok(fact) => fact,
                    Err(error) => return root_analysis_driver_complete(Err(error)),
                };
                let mut seen_settings = SmallSet::with_capacity(constraint_values.len());
                let mut edges = Vec::with_capacity(constraint_values.len());
                let mut children = Vec::with_capacity(constraint_values.len());
                for (index, constraint_value) in constraint_values.iter().enumerate() {
                    let child = root_value!(
                        compute_configured_child(
                            ctx,
                            mode,
                            self.workspace.dupe(),
                            constraint_value.clone(),
                            configured_target.configuration().clone(),
                        )
                        .await
                    );
                    let actual = root_value!(
                        compute_actual_child(ctx, mode, self.workspace.dupe(), child.dupe(),).await
                    );
                    if actual.kind() != &ConfiguredNodeKind::ConstraintValue {
                        return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                            "platform {label} references a non-constraint value {constraint_value}"
                        ))));
                    }
                    let Some(setting) = actual.edges().first().map(|edge| edge.target().clone())
                    else {
                        return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                            "constraint value {constraint_value} has no setting edge"
                        ))));
                    };
                    if !seen_settings.insert(setting) {
                        return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                            "execution platform has duplicate constraint setting: {label}"
                        ))));
                    }
                    edges.push(crate::configured_target::ConfiguredEdge::new(
                        child.key().clone(),
                        crate::configured_target::ConfiguredEdgeKind::PlatformConstraint {
                            index: u32::try_from(index)
                                .expect("platform constraint index fits u32"),
                        },
                    ));
                    children.push(child);
                }
                return root_analysis_driver_complete(
                    native_configured_result(
                        package,
                        self.node.clone(),
                        ConfiguredNodeKind::Platform,
                        native_empty_providers(),
                        target.and_then(|target| target.rule_capability()).cloned(),
                        edges,
                        &children,
                        &[],
                    )
                    .map(|result| result.with_platform_semantic_fact(fact)),
                );
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::NativeToolchain(NativeToolchainTarget::ToolchainType)),
            ) if matches!(
                configured_target.configuration().kind(),
                ConfigurationKind::Target | ConfigurationKind::Exec
            ) =>
            {
                return root_analysis_driver_complete(native_configured_result(
                    package,
                    self.node.clone(),
                    ConfiguredNodeKind::ToolchainType,
                    native_empty_providers(),
                    target.and_then(|target| target.rule_capability()).cloned(),
                    Vec::new(),
                    &[],
                    &[],
                ));
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::NativeToolchain(NativeToolchainTarget::Toolchain {
                    toolchain_type,
                    exec_compatible_with,
                    target_compatible_with,
                    target_settings,
                    ..
                })),
            ) if matches!(
                configured_target.configuration().kind(),
                ConfigurationKind::Target | ConfigurationKind::Exec
            ) =>
            {
                let selector_labels = target_settings
                    .value()
                    .selector_key_labels()
                    .into_iter()
                    .collect::<SmallSet<_>>()
                    .into_iter()
                    .collect();
                let conditions = match prepare_configured_attribute_conditions(
                    ctx,
                    mode,
                    &self.workspace,
                    configured_target.configuration(),
                    selector_labels,
                    false,
                )
                .await
                {
                    LoadingPreparationOutcome::Need(need) => {
                        return LoadingPreparationOutcome::Need(need);
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        return LoadingPreparationOutcome::Complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                        return root_analysis_driver_complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
                };
                let selected_settings =
                    match resolve_configured_attribute(target_settings.value(), &conditions.values)
                    {
                        Ok(CoercedAttributeValue::LabelList(labels)) => labels,
                        Ok(_) => {
                            return root_analysis_driver_complete(Err(AnalysisError::message(
                                "native toolchain target_settings must resolve to a label list",
                            )));
                        }
                        Err(error) => {
                            return root_analysis_driver_complete(Err(AnalysisError::message(
                                format!("resolving native toolchain target_settings: {error}"),
                            )));
                        }
                    };
                let configuration = configured_target.configuration();
                let configured_key = |label| {
                    ConfiguredNodeKey::configured(ConfiguredTargetKey::new(
                        label,
                        configuration.clone(),
                    ))
                };
                let mut inputs = vec![(
                    Some((CompactString::new("toolchain_type"), 0)),
                    configured_key(toolchain_type.clone()),
                )];
                let exec_constraints = exec_compatible_with.value().as_ref();
                let target_constraints = target_compatible_with.value().as_ref();
                for (attribute, labels) in [
                    ("exec_compatible_with", exec_constraints),
                    ("target_compatible_with", target_constraints),
                ] {
                    for (index, label) in labels.iter().cloned().enumerate() {
                        inputs.push((
                            Some((CompactString::new(attribute), index)),
                            configured_key(label),
                        ));
                    }
                }
                inputs.extend(selected_settings.iter().cloned().enumerate().map(
                    |(index, label)| {
                        (
                            Some((CompactString::new("target_settings"), index)),
                            ConfiguredNodeKey::configured(ConfiguredTargetKey::from_label_owner(
                                label,
                                configuration.clone(),
                            )),
                        )
                    },
                ));
                inputs.extend(conditions.packages.iter().cloned().map(|key| (None, key)));
                let cycle_guard = ctx.cycle_guard::<ConfiguredAnalysisCycleGuard>();
                let child_future = ctx.compute_join(inputs, |ctx, (edge, node)| {
                    let key = ConfiguredNodeAnalysisKey::new(self.workspace.dupe(), node.clone())
                        .expect("native toolchain child carries structural configuration");
                    Box::pin(async move {
                        let child = compute_analysis_input(
                            ctx,
                            mode,
                            key,
                            "analyzing native toolchain dependency through DICE",
                        )
                        .await;
                        (edge, node, child)
                    })
                });
                let outcomes = match cycle_guard {
                    Ok(Some(guard)) => match guard.guard_this(child_future).await {
                        Ok(outcomes) => outcomes,
                        Err(cycle) => {
                            return root_analysis_driver_complete(Err(AnalysisError::message(
                                cycle.to_string(),
                            )));
                        }
                    },
                    Ok(None) => child_future.await,
                    Err(error) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(
                            format!("reading configured-analysis cycle guard: {error}"),
                        )));
                    }
                };
                let mut edges = Vec::with_capacity(outcomes.len());
                let mut children = Vec::with_capacity(outcomes.len());
                let mut selector_rows = Vec::new();
                for (edge, _, outcome) in outcomes {
                    let child = root_value!(outcome);
                    if let Some((attribute, index)) = edge {
                        edges.push(crate::configured_target::ConfiguredEdge::new(
                            child.key().clone(),
                            crate::configured_target::ConfiguredEdgeKind::Attribute {
                                attribute,
                                index: u32::try_from(index)
                                    .expect("native toolchain attribute index fits u32"),
                                hidden: false,
                                dependency: ConfiguredAttributeDependency::Target,
                            },
                        ));
                        children.push(child);
                    } else {
                        edges.push(crate::ConfiguredEdge::new(
                            child.key().clone(),
                            crate::ConfiguredEdgeKind::SelectorCondition,
                        ));
                        selector_rows.push(RunfilesPackageClosureRow::from_result(&child));
                    }
                }
                return root_analysis_driver_complete(native_configured_result(
                    package,
                    self.node.clone(),
                    ConfiguredNodeKind::ToolchainDeclaration,
                    native_empty_providers(),
                    target.and_then(|target| target.rule_capability()).cloned(),
                    edges,
                    &children,
                    &selector_rows,
                ));
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::NativeToolchain(native)),
            ) => {
                return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                    "native {} target {label} is incompatible with {} configuration",
                    native.rule_class(),
                    configured_target.configuration().kind(),
                ))));
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::Filegroup { .. }),
            ) => {
                return filegroup::analyze(ctx, mode, &self.workspace, package, configured_target)
                    .await;
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::LabelFlag(_)),
            ) => {
                return label_flag::analyze(ctx, mode, &self.workspace, package, configured_target)
                    .await;
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::Alias { actual }),
            ) => {
                let actual = match actual {
                    slug_loading_v2::package::AliasActual::Visible(actual) => actual,
                    slug_loading_v2::package::AliasActual::NonVisible(actual) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(
                            format!("native alias actual repository is not visible: {actual}"),
                        )));
                    }
                };
                let selector_labels = actual
                    .selector_key_labels()
                    .into_iter()
                    .collect::<SmallSet<_>>()
                    .into_iter()
                    .collect();
                let conditions = match prepare_configured_attribute_conditions(
                    ctx,
                    mode,
                    &self.workspace,
                    configured_target.configuration(),
                    selector_labels,
                    true,
                )
                .await
                {
                    LoadingPreparationOutcome::Need(need) => {
                        return LoadingPreparationOutcome::Need(need);
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        return LoadingPreparationOutcome::Complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                        return root_analysis_driver_complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Ok(conditions))) => conditions,
                };
                let actual = match resolve_configured_attribute(actual, &conditions.values) {
                    Ok(CoercedAttributeValue::Label(actual)) => actual,
                    Ok(_) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(
                            "native alias actual must resolve to a label",
                        )));
                    }
                    Err(error) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(
                            format!("resolving native alias actual: {error}"),
                        )));
                    }
                };
                let inputs = std::iter::once((true, actual.as_ref().clone()))
                    .chain(
                        conditions
                            .packages
                            .iter()
                            .map(|condition| (false, condition.label().clone())),
                    )
                    .collect::<Vec<_>>();
                let cycle_guard = ctx.cycle_guard::<ConfiguredAnalysisCycleGuard>();
                let child_future = ctx.compute_join(inputs, |ctx, (selected, label)| {
                    let configuration = configured_target.configuration().clone();
                    Box::pin(async move {
                        (
                            selected,
                            compute_configured_child(
                                ctx,
                                mode,
                                self.workspace.dupe(),
                                label,
                                configuration,
                            )
                            .await,
                        )
                    })
                });
                let outcomes = match cycle_guard {
                    Ok(Some(guard)) => match guard.guard_this(child_future).await {
                        Ok(outcomes) => outcomes,
                        Err(cycle) => {
                            return root_analysis_driver_complete(Err(AnalysisError::message(
                                cycle.to_string(),
                            )));
                        }
                    },
                    Ok(None) => child_future.await,
                    Err(error) => {
                        return root_analysis_driver_complete(Err(AnalysisError::message(
                            format!("reading configured-analysis cycle guard: {error}"),
                        )));
                    }
                };
                let mut all_need: Option<LoadingPreparationNeeds> = None;
                let mut first_outer = None;
                let mut first_error = None;
                let mut child = None;
                let mut selector_rows = Vec::with_capacity(conditions.packages.len());
                for (selected, outcome) in outcomes {
                    match outcome {
                        LoadingPreparationOutcome::Need(need) => {
                            all_need = Some(match all_need {
                                Some(current) => current
                                    .try_union(&need)
                                    .expect("native alias dependency Needs agree"),
                                None => need,
                            });
                        }
                        LoadingPreparationOutcome::Complete(Err(error))
                            if first_outer.is_none() =>
                        {
                            first_outer = Some(error);
                        }
                        LoadingPreparationOutcome::Complete(Ok(value)) => match value.as_ref() {
                            Ok(result) if selected => child = Some(result.dupe()),
                            Ok(result) => {
                                selector_rows.push(RunfilesPackageClosureRow::from_result(result));
                            }
                            Err(error) if first_error.is_none() => {
                                first_error = Some(error.clone());
                            }
                            Err(_) => {}
                        },
                        _ => {}
                    }
                }
                if let Some(error) = first_outer {
                    return LoadingPreparationOutcome::Complete(Err(error));
                }
                if let Some(need) = all_need {
                    return LoadingPreparationOutcome::Need(need);
                }
                if let Some(error) = first_error {
                    return root_analysis_driver_complete(Err(error));
                }
                let child = child.expect("selected native alias dependency completed");
                let mut edges = vec![crate::configured_target::ConfiguredEdge::new(
                    child.key().clone(),
                    crate::configured_target::ConfiguredEdgeKind::AliasActual {
                        rule_class: child.prerequisite_rule_class().map(CompactString::new),
                    },
                )];
                edges.extend(selector_rows.iter().map(|selector| {
                    crate::ConfiguredEdge::new(
                        selector.owner_key().clone(),
                        crate::ConfiguredEdgeKind::SelectorCondition,
                    )
                }));
                return root_analysis_driver_complete(
                    native_configured_result(
                        package,
                        self.node.clone(),
                        ConfiguredNodeKind::Alias,
                        child.providers().clone(),
                        target.and_then(|target| target.rule_capability()).cloned(),
                        edges,
                        std::slice::from_ref(&child),
                        &selector_rows,
                    )
                    .map(|result| result.with_actual_target(child.actual_target().clone())),
                );
            }
            (
                ConfiguredNodeKey::Configured(configured_target),
                Some(PackageTargetKind::GeneratedFile {
                    generating_rule, ..
                }),
            ) => {
                let producer = label.with_target(
                    TargetName::parse(generating_rule.as_str())
                        .expect("loaded generated-file producer name remains a target name"),
                );
                let child = root_value!(
                    compute_configured_child(
                        ctx,
                        mode,
                        self.workspace.dupe(),
                        producer,
                        configured_target.configuration().clone(),
                    )
                    .await
                );
                let Some(owner) = child.actual_configured_target() else {
                    return root_analysis_driver_complete(Err(AnalysisError::message(
                        "generated file has no resolved configured generating rule",
                    )));
                };
                let providers = file_target_providers(
                    DefaultInfo::from_file_target(derived_artifact(
                        owner,
                        configured_file_path(label),
                    )),
                    Some(&child),
                );
                let edges = vec![crate::configured_target::ConfiguredEdge::new(
                    child.key().clone(),
                    crate::configured_target::ConfiguredEdgeKind::GeneratedBy,
                )];
                return root_analysis_driver_complete(native_configured_result(
                    package,
                    self.node.clone(),
                    ConfiguredNodeKind::GeneratedFile,
                    providers,
                    None,
                    edges,
                    &[child],
                    &[],
                ));
            }
            (ConfiguredNodeKey::Configured(_), Some(PackageTargetKind::StarlarkRule(rule))) => rule,
            (ConfiguredNodeKey::Configured(_), None) => {
                return root_analysis_driver_complete(Err(AnalysisError::target_not_found(
                    label.clone(),
                    package.build_file.clone(),
                )));
            }
            (ConfiguredNodeKey::Configured(_), Some(_)) => {
                return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                    "target `{label}` is not a Starlark rule"
                ))));
            }
            _ => {
                return root_analysis_driver_complete(Err(AnalysisError::new(format!(
                    "configured-node identity `{}` is incompatible with loaded target kind",
                    self.node
                ))));
            }
        };
        let configured_target = self
            .node
            .configured_target()
            .expect("Starlark rule nodes retain structural configuration");
        let target = target.expect("Starlark rule nodes retain their loaded target");
        if let Some(attached) = implementation.attached_aspects().first() {
            let attribute = &implementation.schema()[attached.schema_index() as usize];
            return root_analysis_driver_complete(Err(AnalysisError::message(format!(
                "configured attached aspect application for attribute '{}' is unsupported",
                attribute.declaration_name()
            ))));
        }
        if let Some(delegated) = maybe_compute_rule_transition_delegate(
            ctx,
            mode,
            &self.workspace,
            implementation,
            configured_target,
        )
        .await
        {
            return delegated;
        }
        let (resolved_attributes, selector_packages) = match prepare_configured_rule_attributes(
            ctx,
            mode,
            &self.workspace,
            implementation,
            configured_target.configuration(),
            &[],
            false,
        )
        .await
        {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return root_analysis_driver_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(values))) => values,
        };
        let structural_configuration = configured_target
            .configuration()
            .slug_configuration()
            .expect("production analysis retains structural configuration");
        let native_auto_exec_groups = match structural_configuration.incompatible_auto_exec_groups()
        {
            Ok(value) => value,
            Err(error) => {
                return root_analysis_driver_complete(Err(AnalysisError::message(
                    error.to_string(),
                )));
            }
        };
        let normalized_exec_groups = match normalize_execution_groups(
            package.runfiles_package(),
            implementation.required_toolchains(),
            implementation.declared_exec_groups(),
            &resolved_attributes,
            native_auto_exec_groups,
        ) {
            Ok(value) => value,
            Err(error) => return root_analysis_driver_complete(Err(AnalysisError::message(error))),
        };
        let configured_rows =
            match configured_dependency_rows(implementation, structural_configuration) {
                Ok(rows) => rows,
                Err(error) => return root_analysis_driver_complete(Err(error)),
            };
        let has_exec_dependency = implementation.schema().iter().any(|schema| {
            schema.ordinary_dependency()
                && matches!(
                    schema.dependency_configuration(),
                    AttributeDependencyConfiguration::Exec
                        | AttributeDependencyConfiguration::ExecGroup(_)
                )
        }) || configured_rows.iter().any(|row| row.dependency.tool());
        let mut declared_dependency_keys = Vec::new();
        let target_only_prepared = if has_exec_dependency {
            None
        } else {
            declared_dependency_keys = match root_declared_dependency_keys(
                ctx,
                mode,
                &self.workspace,
                package,
                implementation,
                configured_target,
                &resolved_attributes,
                None,
            )
            .await
            {
                LoadingPreparationOutcome::Need(need) => {
                    return LoadingPreparationOutcome::Need(need);
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    return LoadingPreparationOutcome::Complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                    return root_analysis_driver_complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Ok(keys))) => keys,
            };
            for row in &configured_rows {
                let path_flavor = if row.requires_path_flavor() {
                    match configured_dependency_path_flavor(
                        configured_target.configuration(),
                        row.attribute_name(),
                    ) {
                        Ok(path_flavor) => Some(path_flavor),
                        Err(error) => return root_analysis_driver_complete(Err(error)),
                    }
                } else {
                    None
                };
                declared_dependency_keys.extend(row.keys(path_flavor, |label| {
                    ConfiguredNodeKey::configured(ConfiguredTargetKey::from_label_owner(
                        label,
                        configured_target.configuration().clone(),
                    ))
                }));
            }
            Some(
                match prepare_declared_dependency_keys(
                    ctx,
                    mode,
                    &self.workspace,
                    &mut declared_dependency_keys,
                )
                .await
                {
                    LoadingPreparationOutcome::Need(need) => {
                        return LoadingPreparationOutcome::Need(need);
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        return LoadingPreparationOutcome::Complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                        return root_analysis_driver_complete(Err(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(Ok(prepared))) => prepared,
                },
            )
        };
        let resolution_inputs = normalized_exec_groups
            .rows()
            .iter()
            .enumerate()
            .map(|(index, group)| {
                let key = ConfiguredToolchainResolutionKey::new(
                    self.workspace.dupe(),
                    configured_target.configuration().clone(),
                    group.requirements().clone(),
                )
                .map(|key| key.with_exec_compatible_with(group.constraints().clone()))
                .map(|key| {
                    match configured_target.toolchain_execution_platform() {
                        Some(platform) => key.with_toolchain_execution_platform(platform.clone()),
                        None => key,
                    }
                });
                (index, key)
            })
            .collect::<Vec<_>>();
        if let Some(error) = resolution_inputs
            .iter()
            .find_map(|(_, key)| key.as_ref().err().cloned())
        {
            return root_analysis_driver_complete(Err(error));
        }
        let resolution_outcomes = ctx
            .compute_join(resolution_inputs, |ctx, (index, key)| {
                let key = key.expect("resolution inputs were validated");
                Box::pin(async move {
                    (
                        index,
                        configured_toolchain_resolution_input(ctx, mode, key).await,
                    )
                })
            })
            .await;
        let mut all_need: Option<LoadingPreparationNeeds> = None;
        let mut first_outer = None;
        let mut first_error = None;
        let mut resolutions = vec![None; normalized_exec_groups.rows().len()];
        for (index, outcome) in resolution_outcomes {
            match outcome {
                LoadingPreparationOutcome::Need(need) => {
                    all_need = Some(match all_need {
                        Some(current) => current
                            .try_union(&need)
                            .expect("group resolution Needs agree"),
                        None => need,
                    });
                }
                LoadingPreparationOutcome::Complete(Err(error)) if first_outer.is_none() => {
                    first_outer = Some(error);
                }
                LoadingPreparationOutcome::Complete(Ok(Err(error))) if first_error.is_none() => {
                    first_error = Some(error);
                }
                LoadingPreparationOutcome::Complete(Ok(Ok(value))) => {
                    resolutions[index] = Some(value);
                }
                _ => {}
            }
        }
        if let Some(error) = first_outer {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        if let Some(need) = all_need {
            return LoadingPreparationOutcome::Need(need);
        }
        if let Some(error) = first_error {
            return root_analysis_driver_complete(Err(error));
        }
        let resolutions = resolutions
            .into_iter()
            .map(|resolution| resolution.expect("every group resolution completed"))
            .collect::<Vec<_>>();
        let resolution = &resolutions[0];
        let local_declarations = local_toolchain_declarations(package, configured_target.label());
        let candidate_execution_platforms = match configured_candidate_execution_platforms(
            ctx,
            mode,
            &self.workspace,
            configured_target.configuration(),
            resolutions
                .iter()
                .any(|resolution| !resolution.rows().is_empty()),
            !local_declarations.is_empty(),
        )
        .await
        {
            LoadingPreparationOutcome::Need(need) => return LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return root_analysis_driver_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
        };
        let known_preferred_execution_platform =
            resolution.known_preferred_execution_platform().cloned();
        let mut exec_configurations = BTreeMap::new();
        for (group, resolution) in normalized_exec_groups.rows().iter().zip(&resolutions) {
            let configuration = match execution_configuration(
                ctx,
                configured_target.configuration(),
                resolution.execution_platform().actual().label(),
            )
            .await
            {
                Ok(configuration) => configuration,
                Err(error) => {
                    return root_analysis_driver_complete(Err(AnalysisError::message(format!(
                        "projecting execution-group configuration: {error}"
                    ))));
                }
            };
            exec_configurations.insert(group.identity().clone(), configuration);
        }
        let mut prepared = if has_exec_dependency {
            declared_dependency_keys = match root_declared_dependency_keys(
                ctx,
                mode,
                &self.workspace,
                package,
                implementation,
                configured_target,
                &resolved_attributes,
                Some(&exec_configurations),
            )
            .await
            {
                LoadingPreparationOutcome::Need(need) => {
                    return LoadingPreparationOutcome::Need(need);
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    return LoadingPreparationOutcome::Complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                    return root_analysis_driver_complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Ok(keys))) => keys,
            };
            for row in &configured_rows {
                let dependency_configuration = match row.dependency.exec_group() {
                    Some(group) => match exec_configurations.get(group) {
                        Some(configuration) => configuration,
                        None => {
                            return root_analysis_driver_complete(Err(AnalysisError::message(
                                format!(
                                    "configured dependency `{}` names unknown execution group '{group:?}'",
                                    row.attribute_name()
                                ),
                            )));
                        }
                    },
                    None => configured_target.configuration(),
                };
                let path_flavor = if row.requires_path_flavor() {
                    match configured_dependency_path_flavor(
                        dependency_configuration,
                        row.attribute_name(),
                    ) {
                        Ok(path_flavor) => Some(path_flavor),
                        Err(error) => return root_analysis_driver_complete(Err(error)),
                    }
                } else {
                    None
                };
                let dependency_configuration = dependency_configuration.clone();
                declared_dependency_keys.extend(row.keys(path_flavor, |label| {
                    ConfiguredNodeKey::configured(ConfiguredTargetKey::from_label_owner(
                        label,
                        dependency_configuration.clone(),
                    ))
                }));
            }
            match prepare_declared_dependency_keys(
                ctx,
                mode,
                &self.workspace,
                &mut declared_dependency_keys,
            )
            .await
            {
                LoadingPreparationOutcome::Need(need) => {
                    return LoadingPreparationOutcome::Need(need);
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    return LoadingPreparationOutcome::Complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                    return root_analysis_driver_complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Ok(prepared))) => prepared,
            }
        } else {
            target_only_prepared.expect("target-only dependencies were prepared before resolution")
        };
        for label in package
            .effective_visibility(target)
            .as_ref()
            .map_or(&[][..], |visibility| visibility.dependency_labels())
        {
            let node = ConfiguredNodeKey::null(label.clone());
            let key = match ConfiguredNodeAnalysisKey::new(self.workspace.dupe(), node.clone()) {
                Ok(key) => key,
                Err(error) => return root_analysis_driver_complete(Err(error)),
            };
            prepared.insert(node, key);
        }
        for selector in selector_packages.iter() {
            let key = match ConfiguredNodeAnalysisKey::new(self.workspace.dupe(), selector.clone())
            {
                Ok(key) => key,
                Err(error) => return root_analysis_driver_complete(Err(error)),
            };
            prepared.insert(selector.clone(), key);
        }
        let cycle_guard = ctx.cycle_guard::<ConfiguredAnalysisCycleGuard>();
        let child_future = async {
            let prepared_groups = match prepare_exec_group_contexts(
                ctx,
                mode,
                &self.workspace,
                configured_target,
                &normalized_exec_groups,
                &resolutions,
            )
            .await
            {
                LoadingPreparationOutcome::Need(need) => {
                    return LoadingPreparationOutcome::Need(need);
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    return LoadingPreparationOutcome::Complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                    return analysis_semantic_complete(Err(error));
                }
                LoadingPreparationOutcome::Complete(Ok(Ok(value))) => value,
            };
            let outcomes = ctx
                .compute_join(prepared, |ctx, (node, key)| {
                    Box::pin(async move {
                        let result = match mode {
                            ConfiguredAnalysisMode::Legacy => match ctx.compute(&key).await {
                                Ok(LoadingPreparationOutcome::Need(need)) => {
                                    LoadingPreparationOutcome::Need(need)
                                }
                                Ok(LoadingPreparationOutcome::Complete(value)) => {
                                    LoadingPreparationOutcome::Complete(Ok(value))
                                }
                                Err(error) => {
                                    root_analysis_driver_complete(Err(AnalysisError::new(format!(
                                        "computing dependency `{node}` through DICE: {error}"
                                    ))))
                                }
                            },
                            ConfiguredAnalysisMode::Observed => match ctx
                                .compute(&ConfiguredNodeAnalysisObservationKey(key))
                                .await
                            {
                                Ok(value) => value,
                                Err(error) => {
                                    root_analysis_driver_complete(Err(AnalysisError::new(format!(
                                        "computing dependency `{node}` through DICE: {error}"
                                    ))))
                                }
                            },
                        };
                        (node, result)
                    })
                })
                .await;
            analysis_semantic_complete(Ok((prepared_groups, outcomes)))
        };
        let children = match cycle_guard {
            Ok(Some(guard)) => match guard.guard_this(child_future).await {
                Ok(children) => children,
                Err(cycle) => {
                    return root_analysis_driver_complete(Err(AnalysisError::message(
                        cycle.to_string(),
                    )));
                }
            },
            Ok(None) => child_future.await,
            Err(error) => {
                return root_analysis_driver_complete(Err(AnalysisError::message(format!(
                    "reading configured-analysis cycle guard: {error}"
                ))));
            }
        };
        let (prepared_groups, outcomes) = match children {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Err(error))) => {
                return root_analysis_driver_complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(Ok(children))) => children,
        };
        let candidate_execution_platforms = Some(candidate_execution_platforms);
        let mut all_need: Option<LoadingPreparationNeeds> = None;
        let mut first_outer = None;
        let mut first_error = None;
        let mut computed = SmallMap::with_capacity(outcomes.len());
        for (node, outcome) in outcomes {
            match outcome {
                LoadingPreparationOutcome::Need(need) => {
                    all_need = Some(match all_need {
                        Some(current) => current.try_union(&need).unwrap_or_else(|error| {
                            panic!(
                                "root analysis dependency Needs must be structurally compatible: \
                                 {error:?}"
                            )
                        }),
                        None => need,
                    });
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    if first_outer.is_none() {
                        first_outer = Some(error);
                    }
                }
                LoadingPreparationOutcome::Complete(Ok(value)) => match value.as_ref() {
                    Ok(result) => {
                        computed.insert(node, result.dupe());
                    }
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(error.clone());
                        }
                    }
                },
            }
        }
        if let Some(error) = first_outer {
            return LoadingPreparationOutcome::Complete(Err(error));
        }
        if let Some(need) = all_need {
            return LoadingPreparationOutcome::Need(need);
        }
        if let Some(error) = first_error {
            return root_analysis_driver_complete(Err(error));
        }

        let workspace_status = match ctx
            .compute(&crate::WorkspaceStatusArtifactsKey(self.workspace.dupe()))
            .await
        {
            Ok(value) => value,
            Err(error) => {
                return root_analysis_driver_complete(Err(AnalysisError::message(format!(
                    "computing workspace status descriptors through DICE: {error}"
                ))));
            }
        };
        root_analysis_driver_complete(finish_analysis(
            package,
            target,
            workspace_status,
            configured_target,
            ctx.global_data()
                .get::<Arc<slug_build_api_v2::published_value::PackedEdgeStorage>>()
                .ok()
                .cloned(),
            resolved_attributes,
            &declared_dependency_keys,
            &configured_rows,
            &computed,
            &selector_packages,
            candidate_execution_platforms,
            known_preferred_execution_platform,
            &normalized_exec_groups,
            prepared_groups,
            capture_events,
            event_batch,
        ))
    }
}

#[cfg(test)]
#[path = "dice/target_platform_cpu_tests.rs"]
mod target_platform_cpu_tests;

#[doc(hidden)]
pub use source_file::ObservedSourceFile;
#[doc(hidden)]
pub use source_file::SourceFileContent;
#[doc(hidden)]
pub use source_file::resolve_source_file_input_observed;
