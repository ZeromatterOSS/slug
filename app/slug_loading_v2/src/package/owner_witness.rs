//! The supported subset of StarlarkRuleImplementation's structural equality.
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;

use super::*;
use crate::attrs::owner_witness::write_coerced_attribute;
use crate::attrs::owner_witness::write_provider_id;
use crate::attrs::owner_witness::write_schema;
use crate::function_owner::portable_witness::write_configured_sources;

pub fn write_configured_rule_implementation(
    writer: &mut WitnessWriter<'_>,
    rule: &StarlarkRuleImplementation,
) -> Result<(), WitnessError> {
    let StarlarkRuleImplementation {
        implementation: _,
        definition_source,
        source_identities_by_filename,
        dependencies,
        required_toolchains,
        declared_exec_groups,
        advertised_providers,
        required_fragments,
        attached_subrules,
        subrule_callables: _,
        late_bound_attributes,
        attached_aspects,
        schema,
        values,
        capability,
        build_setting_definition,
        incoming_transition,
        predeclared_outputs,
        output_to_genfiles,
    } = rule;
    if !declared_exec_groups.is_empty()
        || !attached_subrules.direct.is_empty()
        || !attached_subrules.definitions.is_empty()
        || !attached_subrules.lifted_attributes.is_empty()
        || !attached_subrules.spans.is_empty()
        || !attached_aspects.is_empty()
        || build_setting_definition.is_some()
        || incoming_transition.is_some()
        || !predeclared_outputs.is_empty()
    {
        return Err(WitnessError::Unsupported);
    }

    writer.count(dependencies.len())?;
    for dependency in &**dependencies {
        writer.label(dependency)?;
    }
    write_configured_sources(
        writer,
        definition_source,
        source_identities_by_filename.raw(),
    )?;
    writer.count(required_toolchains.len())?;
    for requirement in &**required_toolchains {
        writer.label(requirement.label())?;
        writer.tag(u8::from(requirement.mandatory()))?;
    }
    writer.count(advertised_providers.len())?;
    for provider in &**advertised_providers {
        write_provider_id(writer, provider)?;
    }
    writer.count(required_fragments.len())?;
    for fragment in &**required_fragments {
        writer.text(fragment)?;
    }
    writer.count(schema.len())?;
    for attribute in &**schema {
        write_schema(writer, attribute)?;
    }
    if !late_bound_attributes.is_empty() {
        // These sparse declarations are separate from the schema defaults.
        // Use their actual schema coordinates and preserve provider groups.
        writer.count(late_bound_attributes.len())?;
        for LateBoundRuleAttribute {
            schema_index,
            identity,
            required_providers,
        } in &**late_bound_attributes
        {
            if schema.get(*schema_index as usize).is_none() {
                return Err(WitnessError::Invalid);
            }
            writer.count(*schema_index as usize)?;
            writer.text(identity.field().fragment_name())?;
            writer.text(identity.field().field_name())?;
            writer.text(identity.tools_repository().as_str())?;
            writer.count(required_providers.len())?;
            for alternatives in &**required_providers {
                writer.count(alternatives.len())?;
                for provider in &**alternatives {
                    write_provider_id(writer, provider)?;
                }
            }
        }
    }
    writer.count(values.len())?;
    for AttributeValue {
        declaration_name,
        provenance,
        value,
    } in &**values
    {
        writer.text(declaration_name)?;
        writer.tag(match provenance {
            AttributeProvenance::Explicit => 0,
            AttributeProvenance::Default => 1,
            AttributeProvenance::Implicit => 2,
        })?;
        write_coerced_attribute(writer, value)?;
    }
    let RuleCapability {
        rule_class,
        executable,
        test_kind,
    } = &**capability;
    writer.text(rule_class)?;
    writer.tag(u8::from(*executable))?;
    writer.tag(match test_kind {
        None => 0,
        Some(TestRuleKind::Test) => 1,
        Some(TestRuleKind::Suite) => 2,
    })?;
    writer.tag(u8::from(*output_to_genfiles))
}
