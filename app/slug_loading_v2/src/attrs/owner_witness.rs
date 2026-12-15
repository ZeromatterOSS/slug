//! Complete value and declaration-schema facts for the supported configured owner.
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::analysis_value::owner_witness::WitnessWriter;
use slug_configuration_v2::ConfigurationFieldIdentity;

use super::*;
use crate::subrule::LiftedSubruleAttribute;
use crate::subrule::SubruleAttributeDefault;

type Written = Result<(), WitnessError>;

pub fn write_attribute_kind(writer: &mut WitnessWriter<'_>, value: AttributeKind) -> Written {
    writer.tag(match value {
        AttributeKind::Label => 1,
        AttributeKind::LabelList => 2,
        AttributeKind::StringKeyedLabelDict => 3,
        AttributeKind::LabelKeyedStringDict => 4,
        AttributeKind::LabelListDict => 5,
        AttributeKind::Output => 6,
        AttributeKind::OutputList => 7,
        AttributeKind::String => 8,
        AttributeKind::StringList => 9,
        AttributeKind::StringListDict => 10,
        AttributeKind::Boolean => 11,
        AttributeKind::Integer => 12,
        AttributeKind::IntegerList => 13,
        AttributeKind::StringDict => 14,
    })
}

fn rows<T>(
    writer: &mut WitnessWriter<'_>,
    values: &[T],
    mut write: impl FnMut(&mut WitnessWriter<'_>, &T) -> Written,
) -> Written {
    writer.count(values.len())?;
    for value in values {
        write(writer, value)?;
    }
    Ok(())
}

fn texts(writer: &mut WitnessWriter<'_>, values: &[CompactString]) -> Written {
    rows(writer, values, |writer, value| writer.text(value))
}

pub fn write_coerced_attribute(
    writer: &mut WitnessWriter<'_>,
    value: &CoercedAttributeValue,
) -> Written {
    use CoercedAttributeValue as V;
    match value {
        V::None => writer.tag(0),
        V::Label(label) => {
            writer.tag(1)?;
            writer.label(label)
        }
        V::LabelList(labels) => {
            writer.tag(2)?;
            rows(writer, labels, |writer, label| writer.label(label))
        }
        V::String(value) => {
            writer.tag(3)?;
            writer.text(value)
        }
        V::StringList(values) => {
            writer.tag(4)?;
            texts(writer, values)
        }
        V::StringListDict(values) => {
            writer.tag(5)?;
            rows(writer, values, |writer, (key, value)| {
                writer.text(key)?;
                texts(writer, value)
            })
        }
        V::Boolean(value) => {
            writer.tag(6)?;
            writer.tag(u8::from(*value))
        }
        V::Integer(value) => {
            writer.tag(7)?;
            writer.bytes(&value.to_be_bytes())
        }
        V::IntegerList(values) => {
            writer.tag(8)?;
            rows(writer, values, |writer, value| {
                writer.bytes(&value.to_be_bytes())
            })
        }
        V::StringDict(values) => {
            writer.tag(9)?;
            rows(writer, values, |writer, (key, value)| {
                writer.text(key)?;
                writer.text(value)
            })
        }
        V::StringKeyedLabelDict(values) => {
            writer.tag(10)?;
            rows(writer, values, |writer, (key, value)| {
                writer.text(key)?;
                writer.label(value)
            })
        }
        V::LabelKeyedStringDict(values) => {
            writer.tag(11)?;
            rows(writer, values, |writer, (key, value)| {
                writer.label(key)?;
                writer.text(value)
            })
        }
        V::LabelListDict(values) => {
            writer.tag(12)?;
            rows(writer, values, |writer, (key, value)| {
                writer.text(key)?;
                rows(writer, value, |writer, label| writer.label(label))
            })
        }
        V::Output(label) => {
            writer.tag(13)?;
            writer.label(label)
        }
        V::OutputList(labels) => {
            writer.tag(14)?;
            rows(writer, labels, |writer, label| writer.label(label))
        }
        V::Selector { .. } | V::Concatenation(..) => Err(WitnessError::Unsupported),
    }
}

pub(crate) fn write_provider_id(writer: &mut WitnessWriter<'_>, id: &ProviderIdentity) -> Written {
    match id {
        ProviderIdentity::Builtin(name) => {
            writer.tag(1)?;
            writer.text(name)
        }
        ProviderIdentity::User(id) => {
            writer.tag(2)?;
            writer.text(id.source_label())?;
            writer.text(id.exported_name())
        }
    }
}

pub(crate) fn write_schema(writer: &mut WitnessWriter<'_>, schema: &AttributeSchema) -> Written {
    let AttributeSchema {
        declaration_name,
        query_name,
        kind,
        mandatory,
        configurable,
        label_reachable,
        order_independent,
        ordinary_dependency,
        builtin,
        file_admissibility,
        flags,
        rule_class_admissibility,
        allowed_values,
        allow_empty,
        required_providers,
        default,
        dependency_configuration,
        executable,
    } = schema;
    writer.text(declaration_name)?;
    writer.text(query_name)?;
    write_attribute_kind(writer, *kind)?;
    writer.bytes(&[
        *mandatory as u8,
        *configurable as u8,
        *label_reachable as u8,
        *order_independent as u8,
        *ordinary_dependency as u8,
        *builtin as u8,
        *allow_empty as u8,
        *executable as u8,
    ])?;
    write_dependency_properties(
        writer,
        file_admissibility,
        *flags,
        rule_class_admissibility,
        allowed_values,
        required_providers,
    )?;
    writer.tag(u8::from(default.is_some()))?;
    if let Some(default) = default {
        write_coerced_attribute(writer, default)?;
    }
    match dependency_configuration {
        AttributeDependencyConfiguration::Target => writer.tag(0),
        AttributeDependencyConfiguration::Exec => writer.tag(1),
        AttributeDependencyConfiguration::ExecGroup(name) => {
            writer.tag(2)?;
            writer.text(name)
        }
        AttributeDependencyConfiguration::Starlark(_) => Err(WitnessError::Unsupported),
    }
}

fn write_dependency_properties(
    writer: &mut WitnessWriter<'_>,
    file_admissibility: &FileAdmissibility,
    flags: AttributePropertyFlags,
    rule_class_admissibility: &RuleClassAdmissibility,
    allowed_values: &AllowedAttributeValues,
    required_providers: &[Arc<[ProviderIdentity]>],
) -> Written {
    let FileAdmissibility {
        file_types,
        single_artifact,
    } = file_admissibility;
    writer.tag(u8::from(*single_artifact))?;
    match file_types {
        FileTypes::NoFiles => writer.tag(0)?,
        FileTypes::AnyFile => writer.tag(1)?,
        FileTypes::Suffixes(values) => {
            writer.tag(2)?;
            texts(writer, values)?;
        }
    };
    writer.bytes(&flags.0.to_be_bytes())?;
    match rule_class_admissibility {
        RuleClassAdmissibility::Any => writer.tag(0)?,
        RuleClassAdmissibility::Only(values) => {
            writer.tag(1)?;
            texts(writer, values)?;
        }
    };
    match allowed_values {
        AllowedAttributeValues::None => writer.tag(0)?,
        AllowedAttributeValues::Integer(values) => {
            writer.tag(1)?;
            rows(writer, values, |writer, value| {
                writer.bytes(&value.to_be_bytes())
            })?;
        }
        AllowedAttributeValues::String(values) => {
            writer.tag(2)?;
            texts(writer, values)?;
        }
    };
    rows(writer, required_providers, |writer, row| {
        rows(writer, row, write_provider_id)
    })
}

pub(crate) fn write_configuration_field(
    writer: &mut WitnessWriter<'_>,
    identity: &ConfigurationFieldIdentity,
) -> Written {
    writer.text(identity.field().fragment_name())?;
    writer.text(identity.field().field_name())?;
    writer.text(identity.tools_repository().as_str())
}

/// The declaration writer authenticates the exact owner before writing this
/// row. The configured dependency projection omits raw schema properties.
pub(crate) fn write_lifted_subrule_attribute(
    writer: &mut WitnessWriter<'_>,
    attribute: &LiftedSubruleAttribute,
) -> Written {
    let LiftedSubruleAttribute {
        owner: _,
        user_name,
        rule_name,
        kind,
        configurable,
        default,
        file_admissibility,
        flags,
        rule_class_admissibility,
        allowed_values,
        executable,
        exec_configuration,
        required_providers,
    } = attribute;
    writer.text(user_name)?;
    writer.text(rule_name)?;
    write_attribute_kind(writer, *kind)?;
    writer.bytes(&[
        *configurable as u8,
        *executable as u8,
        *exec_configuration as u8,
    ])?;
    match default {
        SubruleAttributeDefault::Literal(value) => {
            writer.tag(0)?;
            write_coerced_attribute(writer, value)?;
        }
        SubruleAttributeDefault::ConfigurationField(identity) => {
            writer.tag(1)?;
            write_configuration_field(writer, identity)?;
        }
    }
    write_dependency_properties(
        writer,
        file_admissibility,
        *flags,
        rule_class_admissibility,
        allowed_values,
        required_providers,
    )
}
