/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::fmt;

use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_configuration_v2::CommandConfigurationOccurrence;
use slug_configuration_v2::NativeCommandOption;
use slug_identity_v2::TargetPattern;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Build,
    Run,
    Test,
    Query,
    Cquery,
    Aquery,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagDisposition {
    ParseOnly,
    IgnoredCompatible,
    Planned,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ParsedFlag {
    pub raw: String,
    pub name: String,
    pub value: Option<String>,
    pub disposition: FlagDisposition,
}

impl fmt::Debug for ParsedFlag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let repository_environment = self.name == "repo_env";
        let raw = if repository_environment {
            "--repo_env=<redacted>"
        } else {
            self.raw.as_str()
        };
        let value = if repository_environment {
            self.value.as_ref().map(|_| "<redacted>")
        } else {
            self.value.as_deref()
        };
        f.debug_struct("ParsedFlag")
            .field("raw", &raw)
            .field("name", &self.name)
            .field("value", &value)
            .field("disposition", &self.disposition)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum RepositoryEnvironmentOverride {
    Set { name: String, value: String },
    Inherit { name: String },
    Unset { name: String },
}

impl fmt::Debug for RepositoryEnvironmentOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Set { name, .. } => f
                .debug_struct("Set")
                .field("name", name)
                .field("value", &"<redacted>")
                .finish(),
            Self::Inherit { name } => f.debug_struct("Inherit").field("name", name).finish(),
            Self::Unset { name } => f.debug_struct("Unset").field("name", name).finish(),
        }
    }
}

impl RepositoryEnvironmentOverride {
    pub fn name(&self) -> &str {
        match self {
            Self::Set { name, .. } | Self::Inherit { name } | Self::Unset { name } => name,
        }
    }

    pub fn set_value(&self) -> Option<&str> {
        match self {
            Self::Set { value, .. } => Some(value),
            Self::Inherit { .. } | Self::Unset { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryOutputFormat {
    Text,
    Label,
    Graph,
    StreamedJsonProto,
    LabelKind,
    Package,
    Build,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandParseError {
    MissingTarget { command: CommandKind },
    MissingQueryExpression { command: CommandKind },
    InvalidTargetPattern { value: String, message: String },
    InvalidQueryExpression { message: String },
    InvalidFlagValue { flag: String, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPlaceholderError {
    pub command: CommandKind,
    pub owner_stage: &'static str,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedArgv {
    pub flags: Vec<ParsedFlag>,
    pub positionals: Vec<String>,
    pub passthrough: Vec<String>,
}

impl CommandKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Run => "run",
            Self::Test => "test",
            Self::Query => "query",
            Self::Cquery => "cquery",
            Self::Aquery => "aquery",
        }
    }
}

impl CommandPlaceholderError {
    pub const fn planned(
        command: CommandKind,
        owner_stage: &'static str,
        reason: &'static str,
    ) -> Self {
        Self {
            command,
            owner_stage,
            reason,
        }
    }

    pub fn to_json_line(&self) -> String {
        format!(
            "{{\"error\":\"planned_placeholder\",\"command\":\"{}\",\"owner_stage\":\"{}\",\"reason\":\"{}\"}}",
            self.command,
            json_escape(self.owner_stage),
            json_escape(self.reason),
        )
    }
}

impl fmt::Display for CommandKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for FlagDisposition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ParseOnly => "parse_only",
            Self::IgnoredCompatible => "ignored_compatible",
            Self::Planned => "planned",
        })
    }
}

impl fmt::Display for QueryOutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text => f.write_str("text"),
            Self::Label => f.write_str("label"),
            Self::Graph => f.write_str("graph"),
            Self::StreamedJsonProto => f.write_str("streamed_jsonproto"),
            Self::LabelKind => f.write_str("label_kind"),
            Self::Package => f.write_str("package"),
            Self::Build => f.write_str("build"),
            Self::Other(value) => f.write_str(value),
        }
    }
}

impl fmt::Display for CommandParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTarget { command } => write!(f, "{command} requires a target pattern"),
            Self::MissingQueryExpression { command } => {
                write!(f, "{command} requires a query expression")
            }
            Self::InvalidTargetPattern { value, message } => {
                write!(f, "invalid target pattern {value:?}: {message}")
            }
            Self::InvalidQueryExpression { message } => {
                write!(f, "invalid query expression: {message}")
            }
            Self::InvalidFlagValue { flag, message } => {
                write!(f, "invalid value for {flag}: {message}")
            }
        }
    }
}

impl std::error::Error for CommandParseError {}

impl fmt::Display for CommandPlaceholderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_json_line())
    }
}

pub(crate) fn split_args(args: &[impl AsRef<str>]) -> ParsedArgv {
    let mut flags = Vec::new();
    let mut positionals = Vec::new();
    let mut passthrough = Vec::new();
    let mut after_passthrough = false;
    for arg in args {
        let arg = arg.as_ref();
        if after_passthrough {
            passthrough.push(arg.to_owned());
        } else if arg == "--" {
            after_passthrough = true;
        } else if arg.starts_with("--") && arg.len() > 2 {
            flags.push(parse_flag(arg));
        } else {
            positionals.push(arg.to_owned());
        }
    }
    ParsedArgv {
        flags,
        positionals,
        passthrough,
    }
}

pub(crate) fn parse_target_patterns(
    command: CommandKind,
    values: &[String],
) -> Result<Vec<TargetPattern>, CommandParseError> {
    if values.is_empty() {
        return Err(CommandParseError::MissingTarget { command });
    }
    values
        .iter()
        .map(|value| {
            TargetPattern::parse(value).map_err(|message| CommandParseError::InvalidTargetPattern {
                value: value.clone(),
                message,
            })
        })
        .collect()
}

pub(crate) fn parse_single_target(
    command: CommandKind,
    value: Option<&String>,
) -> Result<TargetPattern, CommandParseError> {
    let Some(value) = value else {
        return Err(CommandParseError::MissingTarget { command });
    };
    TargetPattern::parse(value).map_err(|message| CommandParseError::InvalidTargetPattern {
        value: value.clone(),
        message,
    })
}

pub(crate) fn parse_query_expression_for(
    command: CommandKind,
    positionals: &[String],
) -> Result<String, CommandParseError> {
    if positionals.is_empty() {
        return Err(CommandParseError::MissingQueryExpression { command });
    }
    Ok(positionals.join(" "))
}

pub(crate) fn bzlmod_command_policy(
    flags: &[ParsedFlag],
) -> Result<BzlmodCommandPolicyKey, CommandParseError> {
    let (allow_yanked_versions, ignore_dev_dependency) = bzlmod_command_parts(flags)?;
    if let Some(flag) = flags.iter().find(|flag| flag.name == "override_module") {
        return Err(CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message: "--override_module requires a workspace-owned command path".to_owned(),
        });
    }
    normalized_bzlmod_command_policy(allow_yanked_versions, ignore_dev_dependency)
}

pub(crate) fn bzlmod_command_policy_for_workspace(
    flags: &[ParsedFlag],
    workspace: &std::path::Path,
) -> Result<BzlmodCommandPolicyKey, CommandParseError> {
    let (allow_yanked_versions, ignore_dev_dependency) = bzlmod_command_parts(flags)?;
    normalized_bzlmod_command_policy(allow_yanked_versions, ignore_dev_dependency)?;
    let overrides = flags
        .iter()
        .filter(|flag| flag.name == "override_module")
        .map(|flag| {
            flag.value
                .as_deref()
                .ok_or_else(|| CommandParseError::InvalidFlagValue {
                    flag: flag.raw.clone(),
                    message: "expected module-name=path".to_owned(),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    BzlmodCommandPolicyKey::from_flags_with_module_overrides(
        allow_yanked_versions,
        ignore_dev_dependency,
        workspace,
        overrides,
    )
    .map_err(|message| CommandParseError::InvalidFlagValue {
        flag: "--override_module".to_owned(),
        message,
    })
}

fn bzlmod_command_parts(flags: &[ParsedFlag]) -> Result<(Option<&str>, bool), CommandParseError> {
    let allow_yanked_versions = flags
        .iter()
        .rev()
        .find(|flag| flag.name == "allow_yanked_versions")
        .map(|flag| {
            flag.value
                .as_deref()
                .ok_or_else(|| CommandParseError::InvalidFlagValue {
                    flag: flag.raw.clone(),
                    message: "expected 'all' or a comma-separated module@version allowlist"
                        .to_owned(),
                })
        })
        .transpose()?;
    let ignore_dev_dependency = flags
        .iter()
        .rev()
        .find_map(|flag| match flag.name.as_str() {
            "ignore_dev_dependency" => Some(parse_bool_flag(flag, false)),
            "noignore_dev_dependency" => Some(parse_bool_flag(flag, true)),
            _ => None,
        })
        .transpose()?
        .unwrap_or(false);
    Ok((allow_yanked_versions, ignore_dev_dependency))
}

fn normalized_bzlmod_command_policy(
    allow_yanked_versions: Option<&str>,
    ignore_dev_dependency: bool,
) -> Result<BzlmodCommandPolicyKey, CommandParseError> {
    BzlmodCommandPolicyKey::from_flags(allow_yanked_versions, ignore_dev_dependency).map_err(
        |message| CommandParseError::InvalidFlagValue {
            flag: "--allow_yanked_versions".to_owned(),
            message,
        },
    )
}

pub(crate) fn bzlmod_lockfile_mode(
    flags: &[ParsedFlag],
) -> Result<LockfileMode, CommandParseError> {
    let Some(flag) = flags.iter().rev().find(|flag| flag.name == "lockfile_mode") else {
        return Ok(LockfileMode::Update);
    };
    let value = flag
        .value
        .as_deref()
        .ok_or_else(|| CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message: "expected one of off, update, refresh, or error".to_owned(),
        })?;
    LockfileMode::from_bazel_flag_value(value).map_err(|message| {
        CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message,
        }
    })
}

pub(crate) fn bzlmod_registry_urls(flags: &[ParsedFlag]) -> Result<Vec<String>, CommandParseError> {
    flags
        .iter()
        .filter(|flag| flag.name == "registry")
        .map(|flag| {
            flag.value
                .as_deref()
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| CommandParseError::InvalidFlagValue {
                    flag: flag.raw.clone(),
                    message: "expected a non-empty registry URL".to_owned(),
                })
        })
        .collect()
}

pub(crate) fn repository_environment_overrides(
    flags: &[ParsedFlag],
) -> Result<Vec<RepositoryEnvironmentOverride>, CommandParseError> {
    flags
        .iter()
        .filter(|flag| flag.name == "repo_env")
        .map(|flag| {
            let value = flag.value.as_deref().ok_or_else(|| {
                invalid_repository_environment_flag(
                    "expected joined --repo_env=NAME=VALUE, --repo_env=NAME, or --repo_env==NAME",
                )
            })?;
            if value.is_empty() || value == "=" {
                return Err(invalid_repository_environment_flag(
                    "variable definition must be NAME=VALUE, NAME, or =NAME",
                ));
            }
            if let Some(name) = value.strip_prefix('=') {
                return Ok(RepositoryEnvironmentOverride::Unset {
                    name: name.to_owned(),
                });
            }
            if let Some((name, value)) = value.split_once('=') {
                return Ok(RepositoryEnvironmentOverride::Set {
                    name: name.to_owned(),
                    value: value.to_owned(),
                });
            }
            Ok(RepositoryEnvironmentOverride::Inherit {
                name: value.to_owned(),
            })
        })
        .collect()
}

fn invalid_repository_environment_flag(message: &str) -> CommandParseError {
    CommandParseError::InvalidFlagValue {
        flag: "--repo_env=<redacted>".to_owned(),
        message: message.to_owned(),
    }
}

pub fn redact_repository_environment_arg(arg: &str) -> &str {
    if arg.starts_with("--repo_env=") {
        "--repo_env=<redacted>"
    } else {
        arg
    }
}

/// Normalize the value captured from `BZLMOD_ALLOW_YANKED_VERSIONS`.
///
/// Environment access belongs to the CLI request boundary; this function is
/// deliberately pure so one-shot and daemon requests share identical parsing.
pub fn normalize_bzlmod_environment_value(
    value: Option<&str>,
) -> Result<BzlmodEnvironmentPolicyKey, CommandParseError> {
    BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(value).map_err(|message| {
        CommandParseError::InvalidFlagValue {
            flag: "BZLMOD_ALLOW_YANKED_VERSIONS".to_owned(),
            message,
        }
    })
}

pub(crate) fn output_format(flags: &[ParsedFlag]) -> QueryOutputFormat {
    let Some(value) = flags
        .iter()
        .rev()
        .find(|flag| flag.name == "output")
        .and_then(|flag| flag.value.as_deref())
    else {
        return QueryOutputFormat::Text;
    };
    match value {
        "text" => QueryOutputFormat::Text,
        "label" => QueryOutputFormat::Label,
        "graph" => QueryOutputFormat::Graph,
        "streamed_jsonproto" => QueryOutputFormat::StreamedJsonProto,
        "label_kind" => QueryOutputFormat::LabelKind,
        "package" => QueryOutputFormat::Package,
        "build" => QueryOutputFormat::Build,
        other => QueryOutputFormat::Other(other.to_owned()),
    }
}

pub(crate) fn parse_bool_flag(flag: &ParsedFlag, negated: bool) -> Result<bool, CommandParseError> {
    let parsed = match flag.value.as_deref() {
        Some(value) => parse_bool_value(&flag.raw, value)?,
        None => true,
    };
    Ok(if negated { !parsed } else { parsed })
}

pub(crate) fn validate_bare_boolean_flag(flag: &ParsedFlag) -> Result<(), CommandParseError> {
    if flag.value.is_some() {
        return Err(CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message: "Unexpected value after boolean option".to_owned(),
        });
    }
    Ok(())
}

/// Classify the only command occurrences admitted to structural
/// configuration. Contextual declaration/type checks remain DICE-owned.
pub(crate) fn command_configuration_occurrence(
    flag: &ParsedFlag,
) -> Result<Option<CommandConfigurationOccurrence>, CommandParseError> {
    let occurrence = match flag.name.as_str() {
        "extra_toolchains" => CommandConfigurationOccurrence::extra_toolchains(
            required_joined_value(flag, "--extra_toolchains=<patterns>")?,
        ),
        "extra_execution_platforms" => CommandConfigurationOccurrence::extra_execution_platforms(
            required_joined_value(flag, "--extra_execution_platforms=<patterns>")?,
        ),
        name if name
            .strip_prefix("no")
            .and_then(NativeCommandOption::from_name)
            .is_some_and(NativeCommandOption::is_boolean) =>
        {
            if flag.value.is_some() {
                return Err(CommandParseError::InvalidFlagValue {
                    flag: flag.raw.clone(),
                    message: "Boolean no-form does not accept a joined value".to_owned(),
                });
            }
            CommandConfigurationOccurrence::native(
                NativeCommandOption::from_name(
                    name.strip_prefix("no")
                        .expect("guarded boolean no-form has a prefix"),
                )
                .expect("guarded boolean no-form remains admitted"),
                None::<&str>,
                true,
            )
        }
        name if name
            .strip_prefix("no")
            .and_then(NativeCommandOption::from_name)
            .is_some() =>
        {
            return Err(CommandParseError::InvalidFlagValue {
                flag: flag.raw.clone(),
                message: format!(
                    "Illegal use of 'no' prefix on non-boolean option: {}",
                    flag.raw
                ),
            });
        }
        name if NativeCommandOption::from_name(name).is_some() => {
            let option = NativeCommandOption::from_name(name)
                .expect("guarded native command option remains admitted");
            let raw_value = if option.is_boolean() {
                flag.value.as_deref()
            } else {
                Some(required_joined_value(
                    flag,
                    "a joined value for this native option",
                )?)
            };
            CommandConfigurationOccurrence::native(option, raw_value, false)
        }
        _ => return starlark_configuration_occurrence(flag),
    };
    Ok(Some(occurrence))
}

pub(crate) fn starlark_configuration_occurrence(
    flag: &ParsedFlag,
) -> Result<Option<CommandConfigurationOccurrence>, CommandParseError> {
    let name = flag.name.as_str();
    let (label, negated) = if name.starts_with("//") || name.starts_with('@') {
        (name, false)
    } else if let Some(label) = name
        .strip_prefix("no")
        .filter(|label| label.starts_with("//") || label.starts_with('@'))
    {
        (label, true)
    } else {
        return Ok(None);
    };
    CommandConfigurationOccurrence::validate_apparent_starlark_flag(
        label,
        flag.value.as_deref(),
        negated,
    )
    .map_err(|message| CommandParseError::InvalidFlagValue {
        flag: flag.raw.clone(),
        message,
    })?;
    Ok(Some(CommandConfigurationOccurrence::starlark(
        label,
        flag.value.as_deref(),
        negated,
    )))
}

pub(crate) fn archive_distdir_value(flag: &ParsedFlag) -> Result<String, CommandParseError> {
    flag.value
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message: "--distdir requires a non-empty directory".to_owned(),
        })
}

pub(crate) fn archive_repository_cache_value(
    flag: &ParsedFlag,
) -> Result<Option<String>, CommandParseError> {
    let value = required_joined_value(flag, "--repository_cache=<directory>")?;
    if value.is_empty() {
        return Ok(None);
    }
    if value.contains('\0') || !cfg!(target_os = "linux") {
        return Err(CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message: "--repository_cache requires a directory without NUL on Linux".to_owned(),
        });
    }
    Ok(Some(value.to_owned()))
}

fn required_joined_value<'a>(
    flag: &'a ParsedFlag,
    expected: &str,
) -> Result<&'a str, CommandParseError> {
    flag.value
        .as_deref()
        .ok_or_else(|| CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message: format!("expected {expected}"),
        })
}

fn parse_bool_value(flag: &str, value: &str) -> Result<bool, CommandParseError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "t" | "y" => Ok(true),
        "0" | "false" | "no" | "f" | "n" => Ok(false),
        _ => Err(CommandParseError::InvalidFlagValue {
            flag: flag.to_owned(),
            message: "expected a boolean value".to_owned(),
        }),
    }
}

fn parse_flag(raw: &str) -> ParsedFlag {
    let without_prefix = &raw[2..];
    let (name, value) = match without_prefix.split_once('=') {
        Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
        None => (without_prefix.to_owned(), None),
    };
    let disposition = classify_flag(&name);
    ParsedFlag {
        raw: raw.to_owned(),
        name,
        value,
        disposition,
    }
}

fn classify_flag(name: &str) -> FlagDisposition {
    match name {
        "output"
        | "order_output"
        | "output_base"
        | "include_file_write_contents"
        | "noinclude_file_write_contents"
        | "graph:factored"
        | "nograph:factored"
        | "graph:node_limit"
        | "strict_test_suite"
        | "nostrict_test_suite"
        | "config"
        | "allow_yanked_versions"
        | "ignore_dev_dependency"
        | "noignore_dev_dependency"
        | "lockfile_mode"
        | "override_module"
        | "registry"
        | "distdir"
        | "repository_cache"
        | "repo_env" => FlagDisposition::ParseOnly,
        "color" | "show_progress" | "noshow_progress" | "keep_going" => {
            FlagDisposition::IgnoredCompatible
        }
        "build_event_json_file"
        | "build_event_text_file"
        | "remote_cache"
        | "remote_executor"
        | "remote_header"
        | "remote_instance_name"
        | "remote_timeout"
        | "remote_retries"
        | "test_output"
        | "test_env"
        | "runs_per_test"
        | "remote_default_exec_properties"
        | "bes_backend"
        | "bes_results_url" => FlagDisposition::Planned,
        _ => FlagDisposition::Planned,
    }
}

fn json_escape(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            ch if ch.is_control() => escaped.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn occurrence(raw: &str) -> Result<Option<CommandConfigurationOccurrence>, CommandParseError> {
        command_configuration_occurrence(&parse_flag(raw))
    }

    #[test]
    fn cpp_implementation_deps_command_capture_defers_boolean_conversion() {
        for (name, option) in [
            (
                "experimental_cc_implementation_deps",
                NativeCommandOption::ExperimentalCcImplementationDeps,
            ),
            ("start_end_lib", NativeCommandOption::StartEndLib),
            (
                "experimental_save_feature_state",
                NativeCommandOption::ExperimentalSaveFeatureState,
            ),
            (
                "incompatible_remove_legacy_whole_archive",
                NativeCommandOption::IncompatibleRemoveLegacyWholeArchive,
            ),
            (
                "incompatible_use_specific_tool_files",
                NativeCommandOption::IncompatibleUseSpecificToolFiles,
            ),
        ] {
            for (flag, raw, negated) in [
                (format!("--{name}"), None, false),
                (format!("--no{name}"), None, true),
                (format!("--{name}=false"), Some("false"), false),
                (format!("--{name}=invalid"), Some("invalid"), false),
                (format!("--{name}=null"), Some("null"), false),
                (format!("--{name}=NULL"), Some("NULL"), false),
            ] {
                assert_eq!(
                    occurrence(&flag).unwrap(),
                    Some(CommandConfigurationOccurrence::native(option, raw, negated))
                );
            }
            assert!(occurrence(&format!("--no{name}=true")).is_err());
        }
    }

    #[test]
    fn cpp_implementation_deps_public_parse_prepares_values_and_rejects_null_text() {
        use std::sync::Arc;

        use slug_configuration_v2::CppFragmentProjection;
        use slug_configuration_v2::SlugConfiguration;
        use slug_configuration_v2::native::host::AutoCpuToken;
        use slug_configuration_v2::native::host::HostConversionInputs;
        use slug_configuration_v2::native::host::HostPathFlavor;

        use crate::cquery::CqueryRequest;

        let base = SlugConfiguration::default_target(
            &HostConversionInputs::new(
                Some(AutoCpuToken::K8),
                Some(HostPathFlavor::Unix),
                None,
                Arc::from([]),
                Arc::from([]),
            )
            .unwrap(),
        )
        .unwrap();
        for (name, default) in [
            ("experimental_cc_implementation_deps", true),
            ("start_end_lib", true),
            ("incompatible_remove_legacy_whole_archive", true),
            ("incompatible_use_specific_tool_files", true),
            ("experimental_save_feature_state", false),
            ("incompatible_always_include_files_in_data", true),
        ] {
            for (flags, expected) in [
                (vec![], default),
                (vec![format!("--no{name}")], false),
                (vec![format!("--no{name}"), format!("--{name}")], true),
                (vec![format!("--{name}=true"), format!("--{name}=0")], false),
            ] {
                let mut args = vec!["//:probe"];
                args.extend(flags.iter().map(String::as_str));
                let request = CqueryRequest::parse(&args).unwrap();
                let prepared = base
                    .with_command_configuration(
                        base.starlark_options().clone(),
                        &request.configuration_overlay,
                    )
                    .unwrap();
                assert_eq!(
                    prepared.always_include_files_in_data().unwrap(),
                    if name == "incompatible_always_include_files_in_data" {
                        expected
                    } else {
                        true
                    }
                );
                let projection = CppFragmentProjection::new(prepared).unwrap();
                assert_eq!(
                    projection.experimental_cc_implementation_deps().unwrap(),
                    if name == "experimental_cc_implementation_deps" {
                        expected
                    } else {
                        true
                    }
                );
                assert_eq!(
                    projection
                        .incompatible_remove_legacy_whole_archive()
                        .unwrap(),
                    if name == "incompatible_remove_legacy_whole_archive" {
                        expected
                    } else {
                        true
                    }
                );
                assert_eq!(
                    projection.save_feature_state().unwrap(),
                    if name == "experimental_save_feature_state" {
                        expected
                    } else {
                        false
                    }
                );
                assert_eq!(
                    projection.start_end_lib().unwrap(),
                    if name == "start_end_lib" {
                        expected
                    } else {
                        true
                    }
                );
                assert_eq!(
                    projection.incompatible_use_specific_tool_files().unwrap(),
                    if name == "incompatible_use_specific_tool_files" {
                        expected
                    } else {
                        true
                    }
                );
            }
        }
        for name in [
            "experimental_cc_implementation_deps",
            "start_end_lib",
            "incompatible_remove_legacy_whole_archive",
            "incompatible_use_specific_tool_files",
            "force_pic",
            "experimental_save_feature_state",
            "incompatible_always_include_files_in_data",
        ] {
            for text in ["null", "NULL", "invalid", " true", "false "] {
                let flag = format!("--{name}={text}");
                assert!(occurrence(&flag).unwrap().is_some());
                let request = CqueryRequest::parse(&["//:probe", flag.as_str()]).unwrap();
                assert!(
                    base.with_command_configuration(
                        base.starlark_options().clone(),
                        &request.configuration_overlay,
                    )
                    .is_err(),
                    "Configuration must reject {flag}, after Commands captures it"
                );
            }
            assert!(CqueryRequest::parse(&["//:probe", &format!("--no{name}=true")]).is_err());
        }
    }

    #[test]
    fn cpp_compile_string_options_preserve_raw_command_occurrences() {
        for (name, option) in [
            ("conlyopt", NativeCommandOption::Conlyopt),
            ("cxxopt", NativeCommandOption::Cxxopt),
            ("host_copt", NativeCommandOption::HostCopt),
            ("host_conlyopt", NativeCommandOption::HostConlyopt),
            ("host_cxxopt", NativeCommandOption::HostCxxopt),
            ("minimum_os_version", NativeCommandOption::MinimumOsVersion),
        ] {
            for value in ["", "raw, value", "-Dflag=x,y", "null"] {
                assert_eq!(
                    occurrence(&format!("--{name}={value}")).unwrap(),
                    Some(CommandConfigurationOccurrence::native(
                        option,
                        Some(value),
                        false
                    ))
                );
            }
            assert!(occurrence(&format!("--{name}")).is_err());
            assert!(occurrence(&format!("--no{name}")).is_err());
        }
    }

    #[test]
    fn cpp_compile_boolean_options_preserve_no_forms_and_defer_conversion() {
        for (name, option) in [
            ("check_visibility", NativeCommandOption::CheckVisibility),
            (
                "incompatible_filegroup_runfiles_for_data",
                NativeCommandOption::IncompatibleFilegroupRunfilesForData,
            ),
            (
                "incompatible_always_include_files_in_data",
                NativeCommandOption::IncompatibleAlwaysIncludeFilesInData,
            ),
            ("cc_dotd_files", NativeCommandOption::CcDotdFiles),
            ("save_temps", NativeCommandOption::SaveTemps),
            ("stamp", NativeCommandOption::Stamp),
            (
                "strict_system_includes",
                NativeCommandOption::StrictSystemIncludes,
            ),
            (
                "process_headers_in_dependencies",
                NativeCommandOption::ProcessHeadersInDependencies,
            ),
        ] {
            for (flag, raw, negated) in [
                (format!("--{name}"), None, false),
                (format!("--no{name}"), None, true),
                (format!("--{name}=false"), Some("false"), false),
                (format!("--{name}=invalid"), Some("invalid"), false),
            ] {
                assert_eq!(
                    occurrence(&flag).unwrap(),
                    Some(CommandConfigurationOccurrence::native(option, raw, negated))
                );
            }
            assert!(occurrence(&format!("--no{name}=true")).is_err());
        }
    }

    #[test]
    fn cpp_link_configuration_flags_use_existing_typed_command_carrier() {
        for (name, option) in [
            ("fission", NativeCommandOption::Fission),
            ("strip", NativeCommandOption::Strip),
            ("linkopt", NativeCommandOption::Linkopt),
            ("host_linkopt", NativeCommandOption::HostLinkopt),
        ] {
            // Conversion belongs to configuration preparation, not the binder.
            for value in ["", "raw, value", "-Wl,-pie"] {
                assert_eq!(
                    occurrence(&format!("--{name}={value}")).unwrap(),
                    Some(CommandConfigurationOccurrence::native(
                        option,
                        Some(value),
                        false
                    ))
                );
            }
            assert!(occurrence(&format!("--{name}")).is_err());
            assert!(occurrence(&format!("--no{name}")).is_err());
        }
        for (flag, raw, negated) in [
            ("--experimental_omitfp", None, false),
            ("--noexperimental_omitfp", None, true),
            ("--experimental_omitfp=false", Some("false"), false),
        ] {
            assert_eq!(
                occurrence(flag).unwrap(),
                Some(CommandConfigurationOccurrence::native(
                    NativeCommandOption::ExperimentalOmitfp,
                    raw,
                    negated
                ))
            );
        }
        assert!(occurrence("--noexperimental_omitfp=true").is_err());
    }

    #[test]
    fn feature_configuration_flags_preserve_raw_strings_and_boolean_no_forms() {
        for (name, option) in [
            ("features", NativeCommandOption::Features),
            ("host_features", NativeCommandOption::HostFeatures),
        ] {
            for value in ["a,b", "-disabled", "", "null"] {
                assert_eq!(
                    occurrence(&format!("--{name}={value}")).unwrap(),
                    Some(CommandConfigurationOccurrence::native(
                        option,
                        Some(value),
                        false
                    ))
                );
            }
            assert!(occurrence(&format!("--{name}")).is_err());
            assert!(occurrence(&format!("--no{name}")).is_err());
        }
        for (name, option) in [
            ("force_pic", NativeCommandOption::ForcePic),
            (
                "apple_generate_dsym",
                NativeCommandOption::AppleGenerateDsym,
            ),
            (
                "experimental_use_llvm_covmap",
                NativeCommandOption::ExperimentalUseLlvmCovmap,
            ),
            (
                "incompatible_dont_enable_host_nonhost_crosstool_features",
                NativeCommandOption::IncompatibleDontEnableHostNonhostCrosstoolFeatures,
            ),
        ] {
            assert_eq!(
                occurrence(&format!("--{name}")).unwrap(),
                Some(CommandConfigurationOccurrence::native(
                    option,
                    None::<&str>,
                    false
                ))
            );
            assert_eq!(
                occurrence(&format!("--no{name}")).unwrap(),
                Some(CommandConfigurationOccurrence::native(
                    option,
                    None::<&str>,
                    true
                ))
            );
            assert_eq!(
                occurrence(&format!("--{name}=false")).unwrap(),
                Some(CommandConfigurationOccurrence::native(
                    option,
                    Some("false"),
                    false
                ))
            );
            assert!(occurrence(&format!("--no{name}=true")).is_err());
        }
    }

    #[test]
    fn action_environment_flags_use_closed_typed_command_options() {
        assert_eq!(
            occurrence("--action_env=NAME=value").unwrap(),
            Some(CommandConfigurationOccurrence::native(
                NativeCommandOption::ActionEnv,
                Some("NAME=value"),
                false,
            ))
        );
        assert_eq!(
            occurrence("--host_action_env=NAME").unwrap(),
            Some(CommandConfigurationOccurrence::native(
                NativeCommandOption::HostActionEnv,
                Some("NAME"),
                false,
            ))
        );
        for raw in [
            "--incompatible_strict_action_env",
            "--experimental_strict_action_env",
        ] {
            assert_eq!(
                occurrence(raw).unwrap(),
                Some(CommandConfigurationOccurrence::native(
                    NativeCommandOption::IncompatibleStrictActionEnv,
                    None::<&str>,
                    false,
                ))
            );
        }
        for raw in [
            "--noincompatible_strict_action_env",
            "--noexperimental_strict_action_env",
        ] {
            assert_eq!(
                occurrence(raw).unwrap(),
                Some(CommandConfigurationOccurrence::native(
                    NativeCommandOption::IncompatibleStrictActionEnv,
                    None::<&str>,
                    true,
                ))
            );
        }
    }

    #[test]
    fn coverage_output_generator_requires_joined_value_and_is_typed() {
        assert_eq!(
            occurrence("--coverage_output_generator=@tools//coverage:merger").unwrap(),
            Some(CommandConfigurationOccurrence::native(
                NativeCommandOption::CoverageOutputGenerator,
                Some("@tools//coverage:merger"),
                false,
            ))
        );
        assert!(occurrence("--coverage_output_generator").is_err());
        assert!(occurrence("--nocoverage_output_generator").is_err());
        assert_eq!(
            occurrence("--collect_code_coverage=true").unwrap(),
            Some(CommandConfigurationOccurrence::native(
                NativeCommandOption::CollectCodeCoverage,
                Some("true"),
                false,
            ))
        );
        assert_eq!(
            occurrence("--nocollect_code_coverage").unwrap(),
            Some(CommandConfigurationOccurrence::native(
                NativeCommandOption::CollectCodeCoverage,
                None::<&str>,
                true,
            ))
        );
    }

    #[test]
    fn custom_malloc_is_typed_and_known_non_boolean_no_forms_fail_closed() {
        assert_eq!(
            occurrence("--custom_malloc=@tools//malloc:custom").unwrap(),
            Some(CommandConfigurationOccurrence::native(
                NativeCommandOption::CustomMalloc,
                Some("@tools//malloc:custom"),
                false,
            ))
        );
        assert!(occurrence("--custom_malloc").is_err());
        for raw in [
            "--nocustom_malloc",
            "--nocoverage_output_generator",
            "--nofdo_profile",
        ] {
            let error = occurrence(raw).unwrap_err();
            assert!(
                error.to_string().contains(&format!(
                    "Illegal use of 'no' prefix on non-boolean option: {raw}"
                )),
                "{error}"
            );
        }
        assert!(occurrence("--nocollect_code_coverage").is_ok());
        assert_eq!(occurrence("--nounknown_compatible").unwrap(), None);
    }

    #[test]
    fn environment_flags_reject_missing_values_and_joined_boolean_no_forms() {
        assert!(occurrence("--action_env").is_err());
        assert!(occurrence("--host_action_env").is_err());
        assert!(occurrence("--noexperimental_strict_action_env=true").is_err());
        assert_eq!(occurrence("--enable_runfiles=true").unwrap(), None);
        assert_eq!(occurrence("--shell_executable=/bin/sh").unwrap(), None);
    }
}
