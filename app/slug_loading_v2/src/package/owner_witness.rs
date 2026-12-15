//! The supported subset of StarlarkRuleImplementation's structural equality.
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;

use super::*;
use crate::attrs::owner_witness::write_coerced_attribute;
use crate::attrs::owner_witness::write_configuration_field;
use crate::attrs::owner_witness::write_lifted_subrule_attribute;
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
        subrule_callables,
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
        || !attached_aspects.is_empty()
        || build_setting_definition.is_some()
        || incoming_transition.is_some()
        || !predeclared_outputs.is_empty()
    {
        return Err(WitnessError::Unsupported);
    }

    if !attached_subrules.direct.is_empty()
        || !attached_subrules.definitions.is_empty()
        || !attached_subrules.lifted_attributes.is_empty()
        || !attached_subrules.spans.is_empty()
        || !subrule_callables.is_empty()
    {
        write_direct_leaf_subrule(writer, attached_subrules, subrule_callables.len())?;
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
            write_configuration_field(writer, identity)?;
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

/// The producer has one direct definition, one aligned callable and one
/// contiguous attributed span. Nested definitions and additional fragments
/// keep their existing refusal.
fn write_direct_leaf_subrule(
    writer: &mut WitnessWriter<'_>,
    shape: &AttachedSubrules,
    callables: usize,
) -> Result<(), WitnessError> {
    let ([identity], [definition], [span]) = (
        shape.direct.as_ref(),
        shape.definitions.as_ref(),
        shape.spans.as_ref(),
    ) else {
        return Err(WitnessError::Unsupported);
    };
    if !definition.direct_subrules.is_empty()
        || !definition.toolchains.is_empty()
        || definition.fragments.len() > 1
    {
        return Err(WitnessError::Unsupported);
    }
    if callables != 1
        || identity != &definition.identity
        || identity != &span.owner
        || span.start != 0
        || span.len as usize != shape.lifted_attributes.len()
    {
        return Err(WitnessError::Invalid);
    }

    writer.label(identity.defining_label())?;
    writer.text(identity.exported_name())?;
    writer.count(definition.fragments.len())?;
    for fragment in definition.fragments.iter() {
        writer.text(fragment)?;
    }
    // The span and direct/definition identities are exactly determined by
    // this framing. Preserve lifted declaration order as it was produced.
    writer.count(shape.lifted_attributes.len())?;
    for attribute in shape.lifted_attributes.iter() {
        if &attribute.owner != identity {
            return Err(WitnessError::Invalid);
        }
        write_lifted_subrule_attribute(writer, attribute)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use slug_configuration_v2::ConfigurationField;
    use slug_configuration_v2::ConfigurationFieldIdentity;

    use super::*;
    use crate::attrs::{
        AllowedAttributeValues, AttributeKind, AttributePropertyFlag, AttributePropertyFlags,
        FileAdmissibility, RuleClassAdmissibility,
    };
    use crate::subrule::{
        LiftedSubruleAttribute, SubruleAttributeDefault, SubruleAttributeSpan,
        SubruleSemanticDefinition,
    };
    use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;

    fn field(name: &str) -> SubruleAttributeDefault {
        SubruleAttributeDefault::ConfigurationField(ConfigurationFieldIdentity::new(
            ConfigurationField::from_starlark_names("cpp", name).unwrap(),
            CanonicalRepoName::parse("@@bazel_tools").unwrap(),
        ))
    }

    #[test]
    fn direct_leaf_subrule_witness_binds_defaults_flags_order_and_spans() {
        let identity = Arc::new(SubruleIdentity {
            defining_label: CanonicalLabel::parse("@@rules_cc+//fdo:defs.bzl").unwrap(),
            exported_name: "profile".into(),
        });
        let lifted = |name: &str, default| LiftedSubruleAttribute {
            owner: identity.clone(),
            user_name: name.into(),
            rule_name: format!(":@@rules_cc+//fdo:defs.bzl%profile%{name}").into(),
            kind: AttributeKind::Label,
            configurable: true,
            default,
            file_admissibility: FileAdmissibility::default(),
            flags: AttributePropertyFlags::default(),
            rule_class_admissibility: RuleClassAdmissibility::Any,
            allowed_values: AllowedAttributeValues::None,
            executable: false,
            exec_configuration: false,
            required_providers: Arc::from([]),
        };
        let shape = AttachedSubrules {
            direct: Arc::from([identity.clone()]),
            definitions: Arc::from([SubruleSemanticDefinition {
                identity: identity.clone(),
                direct_subrules: Arc::from([]),
                fragments: Arc::new(["cpp".into()].into_iter().collect()),
                toolchains: Arc::from([]),
            }]),
            lifted_attributes: Arc::from([
                lifted("_first", field("fdo_optimize")),
                lifted("_second", field("fdo_profile")),
            ]),
            spans: Arc::from([SubruleAttributeSpan {
                owner: identity.clone(),
                start: 0,
                len: 2,
            }]),
        };
        let prove = |shape: &AttachedSubrules, callables| {
            let mut budget = WitnessBudget::new(128, 4096);
            let mut writer = WitnessWriter::new(&mut budget, b"direct-leaf-subrule-test")?;
            write_direct_leaf_subrule(&mut writer, shape, callables)?;
            Ok(writer.finish())
        };
        let original = prove(&shape, 1).unwrap();

        let mut changed = shape.clone();
        Arc::make_mut(&mut changed.lifted_attributes)[0].default = field("fdo_profile");
        assert_ne!(prove(&changed, 1).unwrap(), original);
        changed = shape.clone();
        let default = &mut Arc::make_mut(&mut changed.lifted_attributes)[0].default;
        let SubruleAttributeDefault::ConfigurationField(field_identity) = default else {
            panic!("expected a typed default");
        };
        *field_identity = ConfigurationFieldIdentity::new(
            field_identity.field(),
            CanonicalRepoName::parse("@@other_tools").unwrap(),
        );
        assert_ne!(prove(&changed, 1).unwrap(), original);
        changed = shape.clone();
        Arc::make_mut(&mut changed.lifted_attributes)[0]
            .flags
            .insert(AttributePropertyFlag::SkipAnalysisTimeFiletypeCheck);
        assert_ne!(prove(&changed, 1).unwrap(), original);
        changed = shape.clone();
        Arc::make_mut(&mut changed.lifted_attributes).swap(0, 1);
        assert_ne!(prove(&changed, 1).unwrap(), original);

        changed = shape.clone();
        let row = &mut Arc::make_mut(&mut changed.lifted_attributes)[0];
        Arc::make_mut(&mut row.owner).exported_name = "foreign".into();
        assert_eq!(prove(&changed, 1), Err(WitnessError::Invalid));
        changed = shape.clone();
        Arc::make_mut(&mut changed.spans)[0].start = 1;
        assert_eq!(prove(&changed, 1), Err(WitnessError::Invalid));
        changed = shape.clone();
        Arc::make_mut(&mut changed.definitions)[0].direct_subrules = Arc::from([identity]);
        assert_eq!(prove(&changed, 1), Err(WitnessError::Unsupported));
        assert_eq!(prove(&shape, 0), Err(WitnessError::Invalid));
        assert_eq!(prove(&shape, 1).unwrap(), original);
    }
}
