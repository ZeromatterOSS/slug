/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::path::Path;

use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_query_v2::QueryOrder;
use slug_query_v2::QueryPolicy;

use crate::common::CommandKind;
use crate::common::CommandParseError;
use crate::common::ParsedFlag;
use crate::common::QueryOutputFormat;
use crate::common::RepositoryEnvironmentOverride;
use crate::common::archive_distdir_value;
use crate::common::archive_repository_cache_value;
use crate::common::bzlmod_command_policy;
use crate::common::bzlmod_command_policy_for_workspace;
use crate::common::bzlmod_lockfile_mode;
use crate::common::bzlmod_registry_urls;
use crate::common::output_format;
use crate::common::parse_bool_flag;
use crate::common::parse_query_expression_for;
use crate::common::repository_environment_overrides;
use crate::common::split_args;
use crate::common::validate_bare_boolean_flag;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryRequest {
    pub expression: String,
    pub output: QueryOutputFormat,
    pub order: QueryOrder,
    pub graph_factored: bool,
    pub slug_graph_receipt: bool,
    pub policy: QueryPolicy,
    pub flags: Vec<ParsedFlag>,
    pub bzlmod_policy: BzlmodCommandPolicyKey,
    pub lockfile_mode: LockfileMode,
    pub registry_urls: Vec<String>,
    pub distdirs: Vec<String>,
    pub repository_cache: Option<String>,
    pub repository_environment_overrides: Vec<RepositoryEnvironmentOverride>,
}

impl QueryRequest {
    pub fn parse(args: &[impl AsRef<str>]) -> Result<Self, CommandParseError> {
        parse_query_like(CommandKind::Query, args, None)
    }

    pub fn parse_at_workspace(
        args: &[impl AsRef<str>],
        workspace: &Path,
    ) -> Result<Self, CommandParseError> {
        parse_query_like(CommandKind::Query, args, Some(workspace))
    }
}

pub(crate) fn parse_query_like(
    command: CommandKind,
    args: &[impl AsRef<str>],
    workspace: Option<&Path>,
) -> Result<QueryRequest, CommandParseError> {
    let parsed = split_args(args);
    let repository_environment_overrides = repository_environment_overrides(&parsed.flags)?;
    let expression = parse_query_expression_for(command, &parsed.positionals)?;
    let output = output_format(&parsed.flags);
    let mut distdirs = Vec::new();
    let mut repository_cache = None;
    let (order, graph_factored, policy, bzlmod_policy, lockfile_mode, registry_urls) = if command
        == CommandKind::Query
    {
        let (order, graph_factored, policy) =
            validate_query_flags(&parsed.flags, &mut distdirs, &mut repository_cache)?;
        (
            order,
            graph_factored,
            policy,
            match workspace {
                Some(workspace) => bzlmod_command_policy_for_workspace(&parsed.flags, workspace)?,
                None => bzlmod_command_policy(&parsed.flags)?,
            },
            bzlmod_lockfile_mode(&parsed.flags)?,
            bzlmod_registry_urls(&parsed.flags)?,
        )
    } else {
        (
            QueryOrder::Auto,
            true,
            QueryPolicy::default(),
            bzlmod_command_policy(&parsed.flags)?,
            bzlmod_lockfile_mode(&parsed.flags)?,
            bzlmod_registry_urls(&parsed.flags)?,
        )
    };
    let slug_graph_receipt = parsed
        .flags
        .iter()
        .any(|flag| flag.name == "slug_graph_receipt");
    if slug_graph_receipt && output == QueryOutputFormat::LabelKind {
        return Err(CommandParseError::InvalidFlagValue {
            flag: "--slug_graph_receipt".to_owned(),
            message: "--output=label_kind is incompatible with the loading graph receipt"
                .to_owned(),
        });
    }
    Ok(QueryRequest {
        expression,
        output,
        order,
        graph_factored,
        slug_graph_receipt,
        policy,
        flags: parsed.flags,
        bzlmod_policy,
        lockfile_mode,
        registry_urls,
        distdirs,
        repository_cache,
        repository_environment_overrides,
    })
}

fn validate_query_flags(
    flags: &[ParsedFlag],
    distdirs: &mut Vec<String>,
    repository_cache: &mut Option<String>,
) -> Result<(QueryOrder, bool, QueryPolicy), CommandParseError> {
    let mut order = QueryOrder::Auto;
    let mut graph_factored = true;
    let mut policy = QueryPolicy::default();
    for flag in flags {
        match flag.name.as_str() {
            "output" => {
                let value =
                    required_query_flag_value(flag, "label, graph, label_kind, or package")?;
                if value == "text" {
                    return Err(CommandParseError::InvalidFlagValue {
                        flag: flag.raw.clone(),
                        message: "Invalid output format 'text'. Valid values are: label, label_kind, build, minrank, maxrank, package, location, graph, xml, proto, streamed_jsonproto, streamed_proto".to_owned(),
                    });
                }
                if value != "label"
                    && value != "graph"
                    && value != "label_kind"
                    && value != "package"
                {
                    return Err(CommandParseError::InvalidFlagValue {
                        flag: flag.raw.clone(),
                        message: format!(
                            "output format '{value}' is recognized but deferred; only label, graph, label_kind, and package are implemented"
                        ),
                    });
                }
            }
            "order_output" => {
                let value = required_query_flag_value(flag, "auto or full")?;
                order = QueryOrder::parse(value).map_err(|error| {
                    CommandParseError::InvalidFlagValue {
                        flag: flag.raw.clone(),
                        message: error.to_string(),
                    }
                })?;
            }
            "output_base" => {
                required_query_flag_value(flag, "a non-empty path")?;
            }
            "registry" => {
                required_query_flag_value(flag, "a non-empty registry URL")?;
            }
            "distdir" => distdirs.push(archive_distdir_value(flag)?),
            "repository_cache" => *repository_cache = archive_repository_cache_value(flag)?,
            "repo_env" | "lockfile_mode" => {}
            "override_module" => {
                flag.value
                    .as_deref()
                    .ok_or_else(|| CommandParseError::InvalidFlagValue {
                        flag: flag.raw.clone(),
                        message: "expected module-name=path".to_owned(),
                    })?;
            }
            "graph:factored" => {
                graph_factored = parse_bool_flag(flag, false)?;
            }
            "nograph:factored" => {
                graph_factored = parse_bool_flag(flag, true)?;
            }
            "graph:node_limit" => {
                let value = required_query_flag_value(flag, "the default value 512")?;
                let limit =
                    value
                        .parse::<i32>()
                        .map_err(|_| CommandParseError::InvalidFlagValue {
                            flag: flag.raw.clone(),
                            message: "expected an integer".to_owned(),
                        })?;
                if limit != 512 {
                    return Err(CommandParseError::InvalidFlagValue {
                        flag: flag.raw.clone(),
                        message: "--graph:node_limit other than 512 is deferred".to_owned(),
                    });
                }
            }
            "strict_test_suite" => {
                policy.strict_test_suite = parse_bool_flag(flag, false)?;
            }
            "nostrict_test_suite" => {
                policy.strict_test_suite = parse_bool_flag(flag, true)?;
            }
            "noshow_progress" | "slug_graph_receipt" => validate_bare_boolean_flag(flag)?,
            _ => {
                return Err(CommandParseError::InvalidFlagValue {
                    flag: flag.raw.clone(),
                    message: "flag is not supported by loading query".to_owned(),
                });
            }
        }
    }
    Ok((order, graph_factored, policy))
}

#[test]
fn loading_graph_receipt_is_an_explicit_bare_flag() {
    let expression = "deps(//app/slug_cli_v2:slug)";
    assert!(
        !QueryRequest::parse(&[expression])
            .unwrap()
            .slug_graph_receipt
    );
    let request =
        QueryRequest::parse(&[expression, "--output=graph", "--slug_graph_receipt"]).unwrap();
    assert!(request.slug_graph_receipt);
    assert_eq!(request.output, QueryOutputFormat::Graph);
    assert!(QueryRequest::parse(&[expression, "--slug_graph_receipt=true"]).is_err());
    assert!(
        QueryRequest::parse(&[expression, "--output=label_kind", "--slug_graph_receipt"]).is_err()
    );
}

#[cfg(test)]
mod label_flag_boundary_tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn loading_query_parses_local_repository_flags() {
        let parsed = QueryRequest::parse(&[
            "//:probe",
            "--registry=file:///local/registry",
            "--distdir=archive",
            "--distdir=/mirror",
            "--distdir=archive",
            "--repository_cache=old",
            "--repository_cache=cache",
            "--lockfile_mode=off",
        ])
        .unwrap();
        assert_eq!(parsed.registry_urls, ["file:///local/registry"]);
        assert_eq!(parsed.distdirs, ["archive", "/mirror", "archive"]);
        assert_eq!(parsed.repository_cache.as_deref(), Some("cache"));
        assert_eq!(parsed.lockfile_mode, LockfileMode::Off);

        let reset = QueryRequest::parse(&[
            "//:probe",
            "--repository_cache=cache",
            "--repository_cache=",
        ])
        .unwrap();
        assert!(reset.repository_cache.is_none());
        assert_eq!(reset.lockfile_mode, LockfileMode::Update);

        for bad in [
            "--distdir",
            "--distdir=",
            "--repository_cache",
            "--lockfile_mode=bad",
        ] {
            assert!(QueryRequest::parse(&["//:probe", bad]).is_err(), "{bad}");
        }
    }

    #[test]
    fn nodep_and_implicit_query_filters_remain_unsupported() {
        for flag in [
            "--implicit_deps",
            "--noimplicit_deps",
            "--nodep_deps",
            "--nonodep_deps",
        ] {
            let error = QueryRequest::parse(&[flag, "deps(//:flag)"]).unwrap_err();
            assert!(
                error.to_string().contains("not supported by loading query"),
                "{error}"
            );
        }
    }
}

fn required_query_flag_value<'a>(
    flag: &'a ParsedFlag,
    expected: &str,
) -> Result<&'a str, CommandParseError> {
    flag.value
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| CommandParseError::InvalidFlagValue {
            flag: flag.raw.clone(),
            message: format!("expected {expected}"),
        })
}
