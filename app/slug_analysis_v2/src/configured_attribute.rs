/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

//! Scratch-only configured attribute selection.
//!
//! Loading owns the retained typed expression. DICE owns condition truth and
//! supplies the declarations used for Bazel's specialization relation. This
//! module only combines those borrowed inputs for one analysis attempt.

use std::fmt;
use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use slug_identity_v2::CanonicalLabel;
use slug_loading_v2::AttributeKind;
use slug_loading_v2::CoercedAttributeValue;
use slug_loading_v2::package::ConfigSettingTarget;

#[derive(Debug, Clone)]
pub(crate) struct ConfiguredAttributeCondition {
    pub(crate) label: CanonicalLabel,
    pub(crate) kind: ConfiguredAttributeConditionKind,
    pub(crate) matches: bool,
}

#[derive(Debug, Clone)]
pub(crate) enum ConfiguredAttributeConditionKind {
    ConfigSetting {
        declaration: ConfigSettingTarget,
        normalized_flags: Arc<[(CanonicalLabel, CompactString)]>,
    },
    ConstraintValue,
}

impl ConfiguredAttributeCondition {
    pub(crate) fn config_setting_declaration(&self) -> Option<&ConfigSettingTarget> {
        match &self.kind {
            ConfiguredAttributeConditionKind::ConfigSetting { declaration, .. } => {
                Some(declaration)
            }
            ConfiguredAttributeConditionKind::ConstraintValue => None,
        }
    }
}

/// One request-local value aligned with the loading declaration. It may be
/// moved into a synchronous evaluator but never enters a configured result.
#[derive(Debug, Clone, Allocative)]
pub(crate) struct ResolvedRuleAttribute {
    pub(crate) declaration_name: CompactString,
    pub(crate) kind: AttributeKind,
    pub(crate) sequence: bool,
    pub(crate) value: Arc<CoercedAttributeValue>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) enum ConfiguredAttributeError {
    MissingCondition(CanonicalLabel),
    NoMatchingCondition(Option<Arc<str>>),
    Ambiguous {
        first: CanonicalLabel,
        second: CanonicalLabel,
    },
    UnsupportedMixedConditions,
    Concatenation(String),
}

impl fmt::Display for ConfiguredAttributeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCondition(label) => {
                write!(f, "configured selector condition was not prepared: {label}")
            }
            Self::NoMatchingCondition(Some(message)) => write!(
                f,
                "configurable attribute has no matching condition and no default condition: {message}"
            ),
            Self::NoMatchingCondition(None) => f.write_str(
                "configurable attribute has no matching condition and no default condition",
            ),
            Self::Ambiguous { first, second } => write!(
                f,
                "configurable attribute has ambiguous matching conditions {first} and {second}"
            ),
            Self::UnsupportedMixedConditions => f.write_str(
                "mixed matching constraint_value and config_setting selector keys are unsupported",
            ),
            Self::Concatenation(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for ConfiguredAttributeError {}

#[derive(Clone, Copy)]
enum AttributeValueRef<'a> {
    Inline(&'a CoercedAttributeValue),
    Shared(&'a Arc<CoercedAttributeValue>),
}

impl<'a> AttributeValueRef<'a> {
    fn value(self) -> &'a CoercedAttributeValue {
        match self {
            Self::Inline(value) => value,
            Self::Shared(value) => value,
        }
    }
}

enum SelectedAttribute<'a> {
    Loaded(AttributeValueRef<'a>),
    Concatenated(CoercedAttributeValue),
}

impl SelectedAttribute<'_> {
    fn value(&self) -> &CoercedAttributeValue {
        match self {
            Self::Loaded(source) => source.value(),
            Self::Concatenated(value) => value,
        }
    }
}

pub(crate) fn resolve_configured_attribute(
    value: &CoercedAttributeValue,
    conditions: &[ConfiguredAttributeCondition],
) -> Result<CoercedAttributeValue, ConfiguredAttributeError> {
    Ok(
        match select_configured_attribute(AttributeValueRef::Inline(value), conditions)? {
            SelectedAttribute::Loaded(source) => source.value().clone(),
            SelectedAttribute::Concatenated(value) => value,
        },
    )
}

/// Keep the loaded allocation when the selected expression already owns its
/// value. Only concatenation constructs new attribute data.
pub(crate) fn resolve_shared_configured_attribute(
    value: &Arc<CoercedAttributeValue>,
    conditions: &[ConfiguredAttributeCondition],
) -> Result<Arc<CoercedAttributeValue>, ConfiguredAttributeError> {
    Ok(
        match select_configured_attribute(AttributeValueRef::Shared(value), conditions)? {
            SelectedAttribute::Loaded(AttributeValueRef::Shared(value)) => value.clone(),
            SelectedAttribute::Loaded(AttributeValueRef::Inline(_)) => {
                unreachable!("shared resolution only traverses shared values")
            }
            SelectedAttribute::Concatenated(value) => Arc::new(value),
        },
    )
}

fn select_configured_attribute<'a>(
    source: AttributeValueRef<'a>,
    conditions: &[ConfiguredAttributeCondition],
) -> Result<SelectedAttribute<'a>, ConfiguredAttributeError> {
    match source.value() {
        CoercedAttributeValue::Selector {
            branches,
            default,
            no_match_error,
        } => {
            let mut matching = Vec::new();
            for (label, branch) in branches.iter() {
                let condition = conditions
                    .iter()
                    .find(|condition| &condition.label == label)
                    .ok_or_else(|| ConfiguredAttributeError::MissingCondition(label.clone()))?;
                if condition.matches {
                    matching.push((condition, branch));
                }
            }
            if matching.is_empty() {
                return default
                    .as_ref()
                    .ok_or_else(|| {
                        ConfiguredAttributeError::NoMatchingCondition(no_match_error.clone())
                    })
                    .and_then(|value| {
                        select_configured_attribute(AttributeValueRef::Shared(value), conditions)
                    });
            }

            // The existing config_setting specialization slice omits constraint
            // settings. Do not choose a possibly wrong winner across provider
            // kinds until the complete mixed refinement relation is owned.
            if matching.iter().any(|(condition, _)| {
                matches!(
                    &condition.kind,
                    ConfiguredAttributeConditionKind::ConstraintValue
                )
            }) && matching.iter().any(|(condition, _)| {
                matches!(
                    &condition.kind,
                    ConfiguredAttributeConditionKind::ConfigSetting { .. }
                )
            }) {
                return Err(ConfiguredAttributeError::UnsupportedMixedConditions);
            }

            let maximal = matching
                .iter()
                .enumerate()
                .filter(|(candidate_index, (candidate, _))| {
                    !matching
                        .iter()
                        .enumerate()
                        .any(|(other_index, (other, _))| {
                            candidate_index != &other_index
                                && match (&other.kind, &candidate.kind) {
                                    (
                                        ConfiguredAttributeConditionKind::ConfigSetting {
                                            declaration: other,
                                            normalized_flags: other_flags,
                                        },
                                        ConfiguredAttributeConditionKind::ConfigSetting {
                                            declaration: candidate,
                                            normalized_flags: candidate_flags,
                                        },
                                    ) => config_setting_refines(
                                        other,
                                        candidate,
                                        other_flags,
                                        candidate_flags,
                                    ),
                                    _ => false,
                                }
                        })
                })
                .map(|(_, value)| *value)
                .collect::<Vec<_>>();
            let resolved = maximal
                .into_iter()
                .map(|(condition, value)| {
                    select_configured_attribute(AttributeValueRef::Shared(value), conditions)
                        .map(|value| (condition, value))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut resolved = resolved.into_iter();
            let (selected, selected_value) =
                resolved.next().expect("matching selector has a maximum");
            if let Some((other, _)) =
                resolved.find(|(_, value)| value.value() != selected_value.value())
            {
                return Err(ConfiguredAttributeError::Ambiguous {
                    first: selected.label.clone(),
                    second: other.label.clone(),
                });
            }
            Ok(selected_value)
        }
        CoercedAttributeValue::Concatenation(left, right) => {
            let left = select_configured_attribute(AttributeValueRef::Shared(left), conditions)?;
            let right = select_configured_attribute(AttributeValueRef::Shared(right), conditions)?;
            left.value()
                .concatenate_resolved(right.value())
                .map(SelectedAttribute::Concatenated)
                .map_err(|error| ConfiguredAttributeError::Concatenation(error.to_string()))
        }
        _ => Ok(SelectedAttribute::Loaded(source)),
    }
}

/// Bazel's ConfigMatchingProvider specialization relation for the admitted
/// native/define/Starlark-flag predicate slice. Constraint predicates remain a
/// separately deferred configured-platform category.
pub(crate) fn config_setting_refines(
    candidate: &ConfigSettingTarget,
    other: &ConfigSettingTarget,
    candidate_flags: &[(CanonicalLabel, CompactString)],
    other_flags: &[(CanonicalLabel, CompactString)],
) -> bool {
    fn native_contains(declaration: &ConfigSettingTarget, key: &str, value: &str) -> bool {
        declaration
            .values()
            .value()
            .iter()
            .any(|(candidate_key, candidate_value)| {
                candidate_key == key && candidate_value == value
            })
            || (key == "define"
                && declaration
                    .define_values()
                    .value()
                    .iter()
                    .any(|(define_key, define_value)| {
                        value == format!("{define_key}={define_value}")
                    }))
    }
    fn contains_define(declaration: &ConfigSettingTarget, key: &str, value: &str) -> bool {
        declaration
            .define_values()
            .value()
            .iter()
            .any(|(candidate_key, candidate_value)| {
                candidate_key == key && candidate_value == value
            })
            || native_contains(declaration, "define", &format!("{key}={value}"))
    }

    let native_subset = other
        .values()
        .value()
        .iter()
        .all(|(key, value)| native_contains(candidate, key, value));
    let define_subset = other
        .define_values()
        .value()
        .iter()
        .all(|(key, value)| contains_define(candidate, key, value));
    let flags_subset = other_flags
        .iter()
        .all(|pair| candidate_flags.contains(pair));
    if !(native_subset && define_subset && flags_subset) {
        return false;
    }

    candidate
        .values()
        .value()
        .iter()
        .any(|(key, value)| !native_contains(other, key, value))
        || candidate
            .define_values()
            .value()
            .iter()
            .any(|(key, value)| !contains_define(other, key, value))
        || candidate_flags
            .iter()
            .any(|pair| !other_flags.contains(pair))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_selection_retains_the_loaded_value_owner() {
        let label = CanonicalLabel::parse("@@//pkg:dependency").unwrap();
        let leaf = Arc::new(CoercedAttributeValue::Label(label.clone()));
        let selected = resolve_shared_configured_attribute(&leaf, &[]).unwrap();
        assert!(Arc::ptr_eq(&selected, &leaf));

        let condition = ConfiguredAttributeCondition {
            label: CanonicalLabel::parse("@@//pkg:condition").unwrap(),
            kind: ConfiguredAttributeConditionKind::ConstraintValue,
            matches: true,
        };
        let expression = Arc::new(CoercedAttributeValue::Selector {
            branches: Arc::from([(condition.label.clone(), leaf.clone())]),
            default: Some(Arc::new(CoercedAttributeValue::None)),
            no_match_error: None,
        });
        let selected = resolve_shared_configured_attribute(&expression, &[condition]).unwrap();
        assert!(Arc::ptr_eq(&selected, &leaf));
        drop((expression, leaf));
        assert_eq!(selected.as_ref(), &CoercedAttributeValue::Label(label));
    }
}
