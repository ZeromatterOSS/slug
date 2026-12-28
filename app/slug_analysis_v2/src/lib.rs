/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

mod analysis_value;
mod build_setting;
mod command_configuration;
mod configured_analysis_cycle_detector;
mod configured_attribute;
mod configured_build_info_action_view;
mod configured_cpp_compile_action_view;
mod configured_runfiles_support_action_view;
mod configured_solib_action_view;
mod configured_spawn_action_view;
mod configured_symlink_action_view;
pub mod configured_target;
mod cquery_starlark;
pub mod dice;
mod exec_group;
mod execution_groups;
mod files_to_run_spawn;
pub mod key;
mod output_groups;
mod package_specification;
pub mod result;
mod runfiles_support;
pub mod starlark_rule;
mod starlark_transition;
mod subrule;
pub mod toolchains;
mod workspace_status;

#[doc(hidden)]
pub use analysis_value::published::receipt_dependency_target_matches;
#[doc(hidden)]
pub use analysis_value::published::ReceiptDirectFileOccurrences;
#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub use analysis_value::published::receipt_direct_file_occurrences;
#[doc(hidden)]
pub use analysis_value::published::verified_direct_file_occurrences;
pub use analysis_value::published::verified_direct_file_occurrences_with_work;
pub use analysis_value::published::verified_string_dictionary_occurrences;
pub use analysis_value::published::ReceiptStringDictionaryOccurrences;
#[doc(hidden)]
pub use analysis_value::published::{FrozenFileDepsetPart, visit_verified_file_depset_occurrences};
#[doc(hidden)]
pub use analysis_value::published::visit_verified_file_list_occurrences;
#[doc(hidden)]
pub use analysis_value::published::visit_verified_string_dictionary_occurrences;
#[doc(hidden)]
pub use analysis_value::published::STREAMED_FILE_LIST_OCCURRENCE_BYTES;
#[doc(hidden)]
pub use analysis_value::published::STREAMED_STRING_DICTIONARY_OCCURRENCE_BYTES;
pub use command_configuration::CommandConfigurationPreparationKey;
pub use command_configuration::CommandConfigurationPreparationObservationKey;
pub use command_configuration::CommandConfigurationPreparationOutcome;
pub use command_configuration::CommandConfigurationPreparationOuterError;
pub use command_configuration::ObservedCommandConfiguration;
pub use command_configuration::ObservedCommandConfigurationPreparationOutcome;
pub use configured_analysis_cycle_detector::analysis_cycle_detector;
pub use configured_build_info_action_view::ConfiguredBuildInfoActionView;
pub use configured_cpp_compile_action_view::ConfiguredCppCompileActionView;
pub use configured_runfiles_support_action_view::ConfiguredRunfilesSupportActionView;
pub use configured_solib_action_view::ConfiguredSolibActionView;
pub use configured_spawn_action_view::ConfiguredSpawnActionView;
pub use configured_symlink_action_view::ConfiguredSymlinkActionView;
pub use configured_target::ConfiguredAttributeDependency;
pub use configured_target::ConfiguredEdge;
pub use configured_target::ConfiguredEdgeKind;
pub use cquery_starlark::CQUERY_STARLARK_SOURCE_MAX_BYTES;
pub use cquery_starlark::CqueryStarlarkError;
pub use cquery_starlark::render_cquery_starlark;
pub use dice::AnalysisError;
pub use dice::AnalysisErrorKind;
pub use dice::ConfiguredConditionKey;
pub use dice::ConfiguredConditionMatch;
pub use dice::ConfiguredConditionOutcome;
pub use dice::ConfiguredNodeAnalysisKey;
#[doc(hidden)]
pub use dice::ConfiguredNodeAnalysisObservationKey;
pub use dice::ConfiguredPlatformKey;
pub use dice::ConfiguredPlatformOutcome;
pub use dice::ConfiguredTargetPlatformKey;
pub use dice::ConfiguredToolchainResolutionKey;
#[doc(hidden)]
pub use dice::ConfiguredToolchainResolutionObservationKey;
#[doc(hidden)]
pub use dice::ObservedCatalogSourceFile;
#[doc(hidden)]
pub use dice::ObservedConfiguredNodeAnalysisPreparationOutcome;
#[doc(hidden)]
pub use dice::ObservedSourceFile;
#[doc(hidden)]
pub use dice::ObservedSourcePath;
pub use dice::RegistrationAnalysisError;
#[doc(hidden)]
pub use dice::SourceFileContent;
#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub use dice::TOOLCHAIN_RESOLUTION_PROBE_LABELS;
#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub use dice::ToolchainResolutionProbeSnapshot;
pub use dice::prepare_configured_node_analysis;
#[doc(hidden)]
pub use dice::prepare_configured_node_analysis_observed;
#[doc(hidden)]
pub use dice::resolve_catalog_source_input_observed;
#[doc(hidden)]
pub use dice::resolve_source_file_input_observed;
#[doc(hidden)]
pub use dice::resolve_source_input_observed;
#[cfg(feature = "native-probe-observer")]
#[doc(hidden)]
pub use dice::toolchain_resolution_probe_snapshot;
pub use exec_group::ConfiguredExecGroup;
pub use execution_groups::ConfiguredExecGroupCollection;
pub use execution_groups::ConfiguredExecGroupRow;
pub use key::ConfigurationChecksum;
pub use key::ConfigurationKey;
pub use key::ConfigurationKind;
pub use key::ConfiguredNodeKey;
pub use key::ConfiguredTargetKey;
pub use result::AnalysisDiagnostic;
pub use result::ConfiguredAction;
pub use result::ConfiguredActionAspectProvenance;
pub use result::ConfiguredActionExecutionState;
pub use result::ConfiguredActionOwnerContext;
pub use result::ConfiguredActionPlatformConstraint;
pub use result::ConfiguredActionToolchainContext;
pub use result::ConfiguredActionView;
pub use result::ConfiguredNodeKind;
pub use result::ConfiguredNodeResult;
pub use result::ConfiguredPlatform;
pub use result::ConfiguredToolchainContextRow;
pub use result::ConfiguredToolchainResolution;
pub use result::ConfiguredToolchainResolutionRow;
pub use result::ConfiguredToolchainSelection;
pub use result::DiagnosticSeverity;
pub use result::PlatformSemanticFact;
pub use result::ToolchainTopology;
pub use slug_loading_v2::LoadingPreparationNeeds as AnalysisPreparationNeeds;
pub use slug_loading_v2::LoadingPreparationOutcome as AnalysisPreparationOutcome;
pub use toolchains::ConstraintSet;
pub use toolchains::ConstraintSetting;
pub use toolchains::ConstraintValue;
pub use toolchains::ExecutionPlatform;
pub use toolchains::RegisteredToolchains;
pub use toolchains::RegisteredToolchainsKey;
pub use toolchains::ResolvedToolchainContext;
pub use toolchains::ToolchainResolution;
pub use toolchains::ToolchainResolutionError;
pub use toolchains::ToolchainResolutionRequest;
pub use toolchains::ToolchainTarget;
pub use toolchains::ToolchainType;
pub use workspace_status::WorkspaceStatusArtifactsKey;
