//! Exact, bounded witness for admitted configured callable inputs.
use std::any::TypeId;

use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisTargetReprKind;
use slug_build_api_v2::DepsetSuccessor;
use slug_build_api_v2::WorkspaceStatusArtifactKind;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_build_api_v2::analysis_value::owner_witness::write_mixed_source_dependency_values;
use slug_build_api_v2::analysis_value::owner_witness::write_source_dependency_values;
use slug_build_api_v2::published_value::FunctionSymbolName;
use slug_loading_v2::attrs::write_attribute_kind;
use slug_loading_v2::attrs::write_coerced_attribute;
use slug_loading_v2::function_owner::write_configured_bzl_owner;
use slug_loading_v2::package::write_configured_rule_implementation;

use super::*;
use crate::result::ConfiguredActionAspectProvenance;
use crate::result::PlatformSemanticFact;

type Written = Result<(), WitnessError>;

// Match the bounded C++ receipt scale. This is prepaid from the optional
// witness budget and applies only when a producer has original provider rows.
const MIXED_DESCRIPTOR_LIMIT: usize = 4096;
const MIXED_SCRATCH_BYTES: usize = 1 << 20;

#[doc(hidden)]
pub fn configured_rule_owner_witness(
    owner: &FunctionEvaluationOwner,
    budget: &mut WitnessBudget,
) -> Result<[u8; 32], WitnessError> {
    budget.charge(1, 0)?;
    let (key, inputs) = configured_rule_parts(owner)?;
    let late_bound = inputs
        .implementation
        .late_bound_rule_attributes()
        .next()
        .is_some();
    let has_subrule = inputs.implementation.attached_subrule_count() != 0;
    let domain: &[u8] = match (late_bound, has_subrule) {
        (false, false) => b"slug-configured-rule-owner-v1",
        (true, false) => b"slug-configured-rule-owner-late-bound-v1",
        (false, true) => b"slug-configured-rule-owner-direct-subrule-v1",
        (true, true) => b"slug-configured-rule-owner-direct-subrule-late-bound-v1",
    };
    let mut writer = WitnessWriter::new(budget, domain)?;
    write_key(&mut writer, &key.key)?;
    write_inputs(&mut writer, inputs)?;
    Ok(writer.finish())
}

#[derive(Clone, Copy)]
pub struct ConfiguredRunfilesDependency<'a> {
    target: &'a ConfiguredTargetKey,
    files: &'a AnalysisDepset,
    dependency: &'a DependencyValidity,
    implementation: &'a StarlarkRuleImplementation,
}

impl<'a> ConfiguredRunfilesDependency<'a> {
    pub fn target(self) -> &'a ConfiguredTargetKey {
        self.target
    }

    pub fn files(self) -> &'a AnalysisDepset {
        self.files
    }

    /// Authenticate the exact artifact exposed by ctx.executable for this
    /// already selected dependency. This does not inspect its producer.
    pub fn executable_for(
        self,
        attribute: &str,
        budget: &mut WitnessBudget,
    ) -> Result<&'a AnalysisArtifact, WitnessError> {
        budget.charge(1, self.dependency.attribute.len())?;
        if self.dependency.attribute != attribute {
            return Err(WitnessError::Unsupported);
        }
        let mut selected = false;
        for schema in self.implementation.schema() {
            budget.charge(1, schema.declaration_name().len())?;
            if schema.declaration_name() == attribute {
                if selected || schema.kind() != AttributeKind::Label || !schema.executable() {
                    return Err(WitnessError::Unsupported);
                }
                selected = true;
            }
        }
        if !selected {
            return Err(WitnessError::Unsupported);
        }
        let executable = self.dependency.executable.as_ref()
            .and_then(|provider| provider.executable())
            .ok_or(WitnessError::Unsupported)?;
        let AnalysisArtifact::Derived { owner, output } = executable else {
            return Err(WitnessError::Unsupported);
        };
        budget.charge(1, owner.configuration().len())?;
        if output.kind() != ActionOutputKind::File || owner != &self.target.artifact_owner() {
            return Err(WitnessError::Unsupported);
        }
        Ok(executable)
    }
}

/// Borrow two ordered DefaultInfo.default_runfiles.files roots and their exact
/// configured dependency keys from the providers supplied to the evaluator.
#[doc(hidden)]
pub fn configured_rule_default_runfiles_pair<'a>(
    owner: &'a FunctionEvaluationOwner,
    expected_owner: &ConfiguredTargetKey,
    attributes: [&str; 2],
    budget: &mut WitnessBudget,
) -> Result<[ConfiguredRunfilesDependency<'a>; 2], WitnessError> {
    budget.charge(1, 0)?;
    let (key, inputs) = configured_rule_parts(owner)?;
    if &key.key != expected_owner || attributes[0] == attributes[1] {
        return Err(WitnessError::Unsupported);
    }
    let mut selected = [None; 2];
    for dependency in &inputs.dependencies {
        budget.charge(1, dependency.attribute.len())?;
        let Some(slot) = attributes
            .iter()
            .position(|name| *name == dependency.attribute.as_str())
        else {
            continue;
        };
        if dependency.filtered
            || dependency.repr_kind != AnalysisTargetReprKind::Rule
            || dependency.alias.is_some()
        {
            return Err(WitnessError::Unsupported);
        }
        let target = dependency.key.configured_target().ok_or(WitnessError::Unsupported)?;
        let files = dependency
            .providers
            .default_runfiles_files_for_witness()
            .ok_or(WitnessError::Unsupported)?;
        let admitted = ConfiguredRunfilesDependency {
            target,
            files,
            dependency,
            implementation: &inputs.implementation,
        };
        if selected[slot].replace(admitted).is_some() {
            return Err(WitnessError::Unsupported);
        }
    }
    let [Some(first), Some(second)] = selected else {
        return Err(WitnessError::Unsupported);
    };
    Ok([first, second])
}

fn configured_rule_parts(
    owner: &FunctionEvaluationOwner,
) -> Result<(&StableKey, &InputValidity), WitnessError> {
    if owner.domain() != FunctionOwnerDomain::ConfiguredRule {
        return Err(WitnessError::Unsupported);
    }
    let key = owner.stable_key();
    let inputs = owner.input_validity();
    // as_any is implemented by the part. Authenticate the actual dynamic type
    // before borrowing private fields through it.
    if Any::type_id(key) != TypeId::of::<StableKey>()
        || Any::type_id(inputs) != TypeId::of::<InputValidity>()
    {
        return Err(WitnessError::Invalid);
    }
    let key = key
        .as_any()
        .downcast_ref::<StableKey>()
        .ok_or(WitnessError::Invalid)?;
    let inputs = inputs
        .as_any()
        .downcast_ref::<InputValidity>()
        .ok_or(WitnessError::Invalid)?;
    Ok((key, inputs))
}

fn optional<T>(
    writer: &mut WitnessWriter<'_>,
    value: Option<T>,
    write: impl FnOnce(&mut WitnessWriter<'_>, T) -> Written,
) -> Written {
    writer.tag(u8::from(value.is_some()))?;
    if let Some(value) = value {
        write(writer, value)?;
    }
    Ok(())
}

fn write_key(writer: &mut WitnessWriter<'_>, key: &ConfiguredTargetKey) -> Written {
    writer.label(key.label())?;
    let config = key
        .configuration()
        .slug_configuration()
        .ok_or(WitnessError::Unsupported)?;
    writer.bytes(config.canonical_bytes())?;
    writer.tag(u8::from(key.should_apply_rule_transition()))?;
    optional(
        writer,
        key.toolchain_execution_platform(),
        |writer, label| writer.label(label),
    )
}

fn write_node_key(writer: &mut WitnessWriter<'_>, key: &ConfiguredNodeKey) -> Written {
    match key {
        ConfiguredNodeKey::Configured(key) => {
            writer.tag(1)?;
            write_key(writer, key)
        }
        ConfiguredNodeKey::Null(label) => {
            writer.tag(2)?;
            writer.label(label)
        }
    }
}

fn write_inputs(writer: &mut WitnessWriter<'_>, input: &InputValidity) -> Written {
    let InputValidity {
        implementation,
        callables,
        dependencies,
        configured_attributes,
        resolved_attributes,
        exec_groups,
        platform_cpu,
        workspace_status,
        runfiles_packages,
        cc_context,
        native_values,
        imports: _,
        retained_owners: _,
        shape: _,
        _original_heaps: _,
    } = input;
    write_configured_rule_implementation(writer, implementation)?;
    let subrules = implementation.attached_subrule_count();
    if callables.len() != subrules.checked_add(1).ok_or(WitnessError::Limit)? {
        return Err(if subrules == 0 {
            WitnessError::Unsupported
        } else {
            WitnessError::Invalid
        });
    }
    if subrules != 0 {
        writer.count(callables.len())?;
    }
    // Loading pairs definition/callable rows in owner order. Analysis
    // records the original rule Def first, followed by those same Defs.
    for callable in callables {
        write_configured_bzl_owner(writer, callable.symbol.owner())?;
        match callable.symbol.name() {
            FunctionSymbolName::Local(ordinal) => {
                writer.tag(0)?;
                writer.bytes(&ordinal.to_be_bytes())?;
            }
            FunctionSymbolName::Exported(name) => {
                writer.tag(1)?;
                writer.text(name)?;
            }
        }
        writer.bytes(&callable.creation_ordinal.to_be_bytes())?;
    }

    writer.count(configured_attributes.len())?;
    for attribute in configured_attributes {
        let ConfiguredAttributeMetadata {
            owner,
            user_name,
            executable,
        } = attribute;
        optional(writer, owner.as_deref(), |writer, owner| {
            writer.label(owner.defining_label())?;
            writer.text(owner.exported_name())
        })?;
        optional(writer, user_name.as_deref(), |writer, name| {
            writer.text(name)
        })?;
        writer.tag(u8::from(*executable))?;
    }
    writer.count(resolved_attributes.len())?;
    for attribute in resolved_attributes {
        let ResolvedAttributeMetadata {
            declaration,
            kind,
            sequence,
            value,
        } = attribute;
        writer.text(declaration)?;
        write_attribute_kind(writer, *kind)?;
        writer.tag(u8::from(*sequence))?;
        write_coerced_attribute(writer, value)?;
    }

    write_exec_groups(writer, exec_groups)?;
    writer.text(platform_cpu)?;
    for artifact in [workspace_status.stable(), workspace_status.volatile()] {
        writer.tag(match artifact.kind() {
            WorkspaceStatusArtifactKind::Stable => 0,
            WorkspaceStatusArtifactKind::Volatile => 1,
        })?;
        writer.bytes(
            artifact
                .root()
                .workspace()
                .as_path()
                .as_os_str()
                .as_encoded_bytes(),
        )?;
    }
    write_runfiles(writer, runfiles_packages, 0)?;
    optional(
        writer,
        cc_context.owner_configuration(),
        |writer, config| writer.bytes(config.canonical_bytes()),
    )?;
    optional(writer, cc_context.owner_features(), |writer, features| {
        for values in [features.enabled(), features.disabled()] {
            writer.count(values.len())?;
            for value in values {
                writer.text(value)?;
            }
        }
        Ok(())
    })?;
    write_action_context(writer, cc_context.owner_default_execution())?;

    writer.count(dependencies.len())?;
    let mut mixed = 0;
    for dependency in dependencies {
        let DependencyValidity {
            key,
            repr_kind,
            alias,
            providers,
            attribute,
            filtered,
            executable: _,
        } = dependency;
        mixed += usize::from(providers.requires_original_witness());
        write_node_key(writer, key)?;
        writer.tag(match repr_kind {
            AnalysisTargetReprKind::Unclassified => 0,
            AnalysisTargetReprKind::Rule => 1,
            AnalysisTargetReprKind::SourceFile => 2,
            AnalysisTargetReprKind::GeneratedFile => 3,
            AnalysisTargetReprKind::Unknown => 4,
            AnalysisTargetReprKind::Alias => 5,
        })?;
        optional(writer, alias.as_deref(), |writer, label| {
            writer.label(label)
        })?;
        writer.text(attribute)?;
        writer.tag(u8::from(*filtered))?;
    }
    let rows = dependencies
        .iter()
        .map(|row| (&row.providers, row.executable.as_ref()));
    if mixed == 0 {
        write_source_dependency_values(writer, rows, native_values)
    } else {
        write_mixed_source_dependency_values(
            writer,
            rows,
            native_values,
            mixed,
            MIXED_DESCRIPTOR_LIMIT,
            MIXED_SCRATCH_BYTES,
        )
    }
}

fn write_group(writer: &mut WitnessWriter<'_>, group: &ConfiguredExecGroup) -> Written {
    match group {
        ConfiguredExecGroup::Default => writer.tag(0),
        ConfiguredExecGroup::Named(name) => {
            writer.tag(1)?;
            writer.text(name)
        }
        ConfiguredExecGroup::Automatic(label) => {
            writer.tag(2)?;
            writer.label(label)
        }
    }
}

fn write_requirements(
    writer: &mut WitnessWriter<'_>,
    values: &[slug_loading_v2::package::ToolchainTypeRequirement],
) -> Written {
    writer.count(values.len())?;
    for value in values {
        writer.label(value.label())?;
        writer.tag(u8::from(value.mandatory()))?;
    }
    Ok(())
}

fn write_exec_groups(
    writer: &mut WitnessWriter<'_>,
    groups: &ConfiguredExecGroupCollection,
) -> Written {
    if groups.toolchain_topology().toolchain().is_some() {
        return Err(WitnessError::Unsupported);
    }
    writer.count(groups.rows().len())?;
    for row in groups.rows() {
        write_group(writer, row.identity())?;
        write_requirements(writer, row.requirements())?;
        writer.count(row.constraints().len())?;
        for label in row.constraints() {
            writer.label(label)?;
        }
        write_action_context(writer, row.action_context())?;
        writer.count(row.owner_runfiles_packages().len())?;
        for closure in row.owner_runfiles_packages() {
            write_node_key(writer, closure.owner_key())?;
            write_runfiles(writer, closure.owner_packages(), 0)?;
        }
    }
    write_requirements(writer, groups.default_declared_requirements())?;
    let topology = groups.toolchain_topology();
    writer.count(topology.candidate_execution_platforms().len())?;
    for platform in topology.candidate_execution_platforms() {
        write_key(writer, platform)?;
    }
    optional(
        writer,
        topology.known_preferred_execution_platform(),
        write_key,
    )?;
    writer.tag(u8::from(groups.use_auto_exec_groups()))
}

fn write_platform_fact(writer: &mut WitnessWriter<'_>, fact: &PlatformSemanticFact) -> Written {
    let PlatformSemanticFact {
        exec_properties,
        missing_toolchain_error,
    } = fact;
    writer.count(exec_properties.len())?;
    for (key, value) in &**exec_properties {
        writer.text(key)?;
        writer.text(value)?;
    }
    optional(
        writer,
        missing_toolchain_error.as_deref(),
        |writer, error| writer.text(error),
    )
}

fn write_action_context(
    writer: &mut WitnessWriter<'_>,
    action: &ConfiguredActionOwnerContext,
) -> Written {
    if action.toolchain().is_some() {
        return Err(WitnessError::Unsupported);
    }
    write_key(writer, action.owner())?;
    write_group(writer, action.exec_group())?;
    optional(writer, action.execution_platform(), write_key)?;
    optional(writer, action.platform_fact(), write_platform_fact)?;
    optional(writer, action.raw_platform_fact(), write_platform_fact)?;
    writer.count(action.platform_constraints().len())?;
    for constraint in action.platform_constraints() {
        write_key(writer, constraint.constraint_value())?;
        write_key(writer, constraint.constraint_setting())?;
        optional(
            writer,
            constraint.default_constraint_value(),
            |writer, label| writer.label(label),
        )?;
    }
    writer.tag(match action.aspect() {
        ConfiguredActionAspectProvenance::Absent => 0,
    })
}

fn write_runfiles(
    writer: &mut WitnessWriter<'_>,
    packages: &RunfilesPackageDepset,
    depth: usize,
) -> Written {
    if depth > slug_build_api_v2::callable_graph::CALLABLE_GRAPH_DEPTH_LIMIT {
        return Err(WitnessError::Limit);
    }
    writer.tag(match packages.order() {
        DepsetOrder::Default => 0,
        DepsetOrder::Postorder => 1,
        DepsetOrder::Preorder => 2,
        DepsetOrder::Topological => 3,
    })?;
    writer.count(packages.depth())?;
    let rows = packages.successors();
    writer.count(rows.len())?;
    for row in rows {
        match row {
            DepsetSuccessor::Direct(row) => {
                writer.tag(1)?;
                writer.text(row.package().repo().as_str())?;
                writer.text(row.package().package().as_str())?;
                let mapping = row.mapping();
                writer.count(mapping.entries().len())?;
                for (apparent, canonical) in mapping.entries() {
                    writer.text(apparent.as_str())?;
                    writer.text(canonical.as_str())?;
                }
                optional(writer, mapping.compact_group(), |writer, group| {
                    writer.text(group)
                })?;
            }
            DepsetSuccessor::Transitive(child) => {
                writer.tag(2)?;
                write_runfiles(writer, &child, depth + 1)?;
            }
        }
    }
    Ok(())
}
