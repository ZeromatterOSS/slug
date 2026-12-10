//! Bazel's default Make-variable suppliers and template expansion.
use slug_configuration_v2::SlugConfiguration;
use slug_loading_v2::package::StarlarkRuleImplementation;
use starlark::values::FrozenHeap;
use starlark::values::dict::FrozenDictRef;

use super::*;

#[derive(Debug, Clone, Copy, Trace, Allocative)]
pub(super) struct PreparedMakeVariables {
    pub(super) collected: FrozenValue,
    pub(super) first_provider_overrides: Option<FrozenValue>,
}

impl PreparedMakeVariables {
    fn lookup(&self, name: &str) -> Option<&str> {
        self.first_provider_overrides
            .and_then(FrozenDictRef::from_frozen_value)
            .and_then(|variables| variables.get_str(name))
            .or_else(|| {
                FrozenDictRef::from_frozen_value(self.collected)
                    .expect("prepared Make variables are a frozen dict")
                    .get_str(name)
            })
            .and_then(|value| value.to_value().unpack_str())
    }
}

pub(super) fn prepare(
    heap: &FrozenHeap,
    configuration: Option<&SlugConfiguration>,
    platform_cpu: &str,
    root: &DerivedArtifactRoot,
    implementation: &StarlarkRuleImplementation,
    dependencies: &[PreparedDependency],
    groups: &ConfiguredExecGroupCollection,
) -> Result<PreparedMakeVariables, CompactString> {
    let configuration = configuration
        .ok_or_else(|| CompactString::from("ctx.var requires structural configuration"))?;
    let inputs = configuration
        .make_variable_inputs()
        .map_err(|error| CompactString::from(error.to_string()))?;

    // RuleContext900–939: prerequisites are visited in these fixed attribute
    // slots, preserving each slot's configured target encounter order.
    let mut providers = SmallMap::<&str, &str>::new();
    let mut first_provider_overrides = SmallMap::new();
    for name in [
        "toolchains",
        ":cc_toolchain",
        "$toolchains",
        "$cc_toolchain",
    ] {
        for schema in implementation.schema() {
            let declaration = schema.declaration_name();
            let late_bound = implementation
                .late_bound_rule_attributes()
                .any(|(attribute, _)| attribute == declaration);
            let matches = if late_bound {
                name.strip_prefix(':') == declaration.strip_prefix('_') && name.starts_with(':')
            } else {
                schema.query_name() == name
            };
            if !matches {
                continue;
            }
            for dependency in dependencies
                .iter()
                .filter(|dependency| !dependency.filtered && dependency.attribute == declaration)
            {
                if let Some(info) = dependency.providers.template_variable_info() {
                    for (key, value) in info.variables() {
                        record_provider_variable(
                            &mut providers,
                            &mut first_provider_overrides,
                            key.as_str(),
                            value.as_str(),
                        );
                    }
                }
            }
        }
    }

    // Resolved-context order is not yet proven equivalent. Admit only results
    // independent of that order; refusing conflicts also applies when defines
    // would mask them. No caller, repository, or expected-effect admission.
    let mut resolved = SmallMap::<&str, &str>::new();
    for group in groups.rows() {
        let Some(context) = group.action_context().toolchain() else {
            continue;
        };
        for row in context.rows() {
            let Some(info) = row
                .selected()
                .and_then(|selection| selection.template_variable_info())
            else {
                continue;
            };
            for (key, value) in info.variables() {
                let key = key.as_str();
                let value = value.as_str();
                if resolved.get(key).is_some_and(|previous| *previous != value) {
                    return Err(format!(
                        "ctx.var conflicting resolved-toolchain variable `{key}` is unsupported until supplier encounter order is modeled"
                    ).into());
                }
                resolved.insert(key, value);
            }
        }
    }
    for (key, value) in resolved {
        record_provider_variable(&mut providers, &mut first_provider_overrides, key, value);
    }
    // MakeVariableSupplier79–84 sorts the combined provider supplier globally,
    // after last-wins collection, rather than sorting each provider separately.
    let mut provider_entries = providers.into_iter().collect::<Vec<_>>();
    provider_entries.sort_unstable_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));

    // ConfigurationMakeVariableContext75–82 merges reverse-priority suppliers
    // without moving an existing key. Package vardef has no admitted producer:
    // Loading rejects that unsupported package input before analysis.
    let mut variables = SmallMap::new();
    variables.insert("TARGET_CPU", platform_cpu);
    variables.insert("COMPILATION_MODE", inputs.compilation_mode());
    variables.insert("BINDIR", root.path());
    variables.insert("GENDIR", root.path());
    for (key, value) in provider_entries {
        variables.insert(key, value);
    }
    for (key, value) in inputs.defines() {
        variables.insert(key, value);
        first_provider_overrides.shift_remove(key);
    }
    let overrides = first_provider_overrides
        .into_iter()
        .filter(|(key, value)| variables.get(key) != Some(value))
        .collect::<Vec<_>>();
    Ok(PreparedMakeVariables {
        collected: heap.alloc(AllocDict(variables)),
        first_provider_overrides: (!overrides.is_empty()).then(|| heap.alloc(AllocDict(overrides))),
    })
}

fn record_provider_variable<'a>(
    collected: &mut SmallMap<&'a str, &'a str>,
    first_provider_overrides: &mut SmallMap<&'a str, &'a str>,
    key: &'a str,
    value: &'a str,
) {
    if let Some(previous) = collected.insert(key, value)
        && previous != value
    {
        // Bazel's provider supplier uses the first value for lookup but
        // collects the last value for ctx.var.
        first_provider_overrides.entry(key).or_insert(previous);
    }
}

const MAKE_OUTPUT_BYTES: usize = 1024 * 1024;
const MAKE_INSPECT_BYTES: usize = 4 * MAKE_OUTPUT_BYTES;
const MAKE_RECURSION_LIMIT: usize = 10;

pub(super) fn expand<'v>(
    command: &str,
    substitutions: Value<'v>,
    configured: Result<&PreparedMakeVariables, &CompactString>,
) -> anyhow::Result<String> {
    let substitutions = DictRef::from_value(substitutions)
        .ok_or_else(|| anyhow::anyhow!("additional_substitutions must be a dict of strings"))?;
    let mut remaining = MAKE_INSPECT_BYTES;
    for (key, value) in substitutions.iter() {
        let (Some(key), Some(value)) = (key.unpack_str(), value.unpack_str()) else {
            anyhow::bail!("additional_substitutions must be a dict of strings");
        };
        inspect(
            key.len().saturating_add(value.len()).saturating_add(1),
            &mut remaining,
        )?;
    }

    let lookup = |name: &str| {
        if let Some(value) = substitutions.get_str(name) {
            return Ok(value.unpack_str());
        }
        Ok(configured
            .map_err(|error| anyhow::anyhow!("{error}"))?
            .lookup(name))
    };
    let mut result = String::new();
    expand_into(command, &lookup, 0, &mut remaining, &mut result)?;
    Ok(result)
}

fn expand_into<'v>(
    mut command: &str,
    lookup: &impl Fn(&str) -> anyhow::Result<Option<&'v str>>,
    depth: usize,
    remaining: &mut usize,
    result: &mut String,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        depth <= MAKE_RECURSION_LIMIT,
        "potentially unbounded recursion during expansion of '{command:.96}'"
    );
    // Account for each pass over input, including replacements yielding no
    // output, so generated templates cannot amplify inspections unchecked.
    inspect(command.len().max(1), remaining)?;
    while let Some((literal, tail)) = command.split_once('$') {
        append(result, literal)?;
        if let Some(rest) = tail.strip_prefix('$') {
            append(result, "$")?;
            command = rest;
            continue;
        }
        let (name, rest) = variable(tail)?;
        if let Some((function, _)) = name.split_once(' ') {
            anyhow::bail!("$({function:.96}) not defined");
        }
        let value = lookup(name)?.ok_or_else(|| anyhow::anyhow!("$({name:.96}) not defined"))?;
        if value == name {
            append(result, value)?;
        } else {
            expand_into(value, lookup, depth + 1, remaining, result)?;
        }
        command = rest;
    }
    append(result, command)
}

fn variable(tail: &str) -> anyhow::Result<(&str, &str)> {
    if let Some(inside) = tail.strip_prefix('(') {
        return inside
            .split_once(')')
            .ok_or_else(|| anyhow::anyhow!("unterminated variable reference"));
    }
    if matches!(tail.as_bytes().first(), Some(b'@' | b'<' | b'^')) {
        return Ok(tail.split_at(1));
    }
    if let Some(inside) = tail.strip_prefix('{') {
        let (name, _) = inside
            .split_once('}')
            .ok_or_else(|| anyhow::anyhow!("unterminated variable reference"))?;
        anyhow::bail!(
            "'${{{name:.96}}}' syntax is not supported; use '$({name:.96})' or escape '$' as '$$'"
        );
    }
    anyhow::ensure!(!tail.is_empty(), "unterminated $");
    let end = tail
        .char_indices()
        .skip(1)
        .find(|(_, c)| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '\u{200c}' | '\u{200d}')))
        .map_or(tail.len(), |(index, _)| index);
    let name = &tail[..end];
    anyhow::bail!(
        "'${name:.96}' syntax is not supported; use '$({name:.96})' or escape '$' as '$$'"
    )
}

fn inspect(bytes: usize, remaining: &mut usize) -> anyhow::Result<()> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or_else(|| anyhow::anyhow!("Make variable expansion work limit"))?;
    Ok(())
}

fn append(output: &mut String, text: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        text.len() <= MAKE_OUTPUT_BYTES - output.len(),
        "Make variable expansion output byte limit"
    );
    output.try_reserve(text.len())?;
    output.push_str(text);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expansion_matches_precedence_recursion_and_escaped_dollars() {
        let module = Module::new();
        let frozen = module.frozen_heap();
        let configured = PreparedMakeVariables {
            collected: frozen.alloc(AllocDict([("KEY", "last"), ("BASE", "fallback")])),
            first_provider_overrides: Some(frozen.alloc(AllocDict([("KEY", "first")]))),
        };
        let substitutions = module.heap().alloc(AllocDict([
            ("BASE", "override"),
            ("NEST", "$(KEY):$@"),
            ("@", "single"),
        ]));
        assert_eq!(
            expand(
                "$(NEST) $${pwd}/$$TOKEN $(BASE)",
                substitutions,
                Ok(&configured),
            )
            .unwrap(),
            "first:single ${pwd}/$TOKEN override",
        );
        let unsupported = CompactString::new("unsupported configuration");
        assert_eq!(
            expand("$(BASE)", substitutions, Err(&unsupported)).unwrap(),
            "override"
        );
        let invalid = module.heap().alloc(AllocDict([("UNUSED", 1)]));
        assert!(expand("literal", invalid, Ok(&configured)).is_err());
    }

    #[test]
    fn expansion_rejects_invalid_syntax_cycles_and_work_amplification() {
        let module = Module::new();
        let substitutions = module
            .heap()
            .alloc(AllocDict([("A", "$(B)"), ("B", "$(A)")]));
        let unavailable = CompactString::new("no configured variables");
        for (command, error) in [
            ("$", "unterminated $"),
            ("$(A", "unterminated variable reference"),
            ("${A}", "syntax is not supported"),
            ("$A", "syntax is not supported"),
            ("$(location :file)", "$(location) not defined"),
            ("$(A)", "potentially unbounded recursion"),
        ] {
            assert!(
                expand(command, substitutions, Err(&unavailable))
                    .unwrap_err()
                    .to_string()
                    .contains(error),
                "{command}"
            );
        }
        let mut result = String::new();
        let mut remaining = 5;
        assert!(
            expand_into("$(A)", &|_| Ok(Some("xx")), 0, &mut remaining, &mut result)
                .unwrap_err()
                .to_string()
                .contains("work limit")
        );
        assert!(
            append(&mut result, &"x".repeat(MAKE_OUTPUT_BYTES + 1))
                .unwrap_err()
                .to_string()
                .contains("output byte limit")
        );
    }
}
