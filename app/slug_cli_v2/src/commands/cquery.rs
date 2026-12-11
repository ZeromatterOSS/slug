/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory.
 * You may select, at your option, one of the above-listed licenses.
 */

use std::path::Path;

use slug_commands_v2::CommandKind;
use slug_commands_v2::cquery::CqueryOutputMode;
use slug_commands_v2::cquery::CqueryRequest;
use slug_commands_v2::normalize_bzlmod_environment_value;
use slug_core_v2::error::json_escape;
use slug_core_v2::runtime::ArchiveDistdirPolicy;
use slug_core_v2::runtime::CqueryCommandError;
use slug_core_v2::runtime::TerminalOutput;
use slug_core_v2::runtime::capture_cquery_starlark_file;
use slug_core_v2::runtime::format_cquery_starlark_file;
use slug_core_v2::runtime::publish_cquery_starlark_file;
use slug_server_v2::CqueryOutput;

use super::RuntimeStartup;

pub fn run(argv: Vec<String>) -> i32 {
    run_with_startup(argv, RuntimeStartup::Generic)
}

pub(super) fn run_with_startup(argv: Vec<String>, startup: RuntimeStartup) -> i32 {
    let workspace = match std::env::current_dir() {
        Ok(workspace) => workspace,
        Err(error) => return emit_error(&error.to_string(), "one-shot"),
    };
    let request = match CqueryRequest::parse_at_workspace(&argv, &workspace) {
        Ok(request) => request,
        Err(error) => return super::emit_result(CommandKind::Cquery, argv, Err(error)),
    };
    let output = match capture_output(&request.output_mode) {
        Ok(output) => output,
        Err(error) => {
            let runtime_mode = if request.output_base.is_some() {
                "daemon"
            } else {
                "one-shot"
            };
            return emit_error(&error, runtime_mode);
        }
    };
    let repository_environment = match super::repository_environment::capture_repository_environment(
        &workspace,
        &request.repository_environment_overrides,
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => return super::emit_result(CommandKind::Cquery, argv, Err(error)),
    };
    let environment_value = match super::build::capture_bzlmod_allow_yanked_versions() {
        Ok(value) => value,
        Err(error) => return super::emit_result(CommandKind::Cquery, Vec::new(), Err(error)),
    };
    let environment_policy = match normalize_bzlmod_environment_value(environment_value.as_deref())
    {
        Ok(policy) => policy,
        Err(error) => return super::emit_result(CommandKind::Cquery, Vec::new(), Err(error)),
    };
    if let Some(output_base) = request.output_base.clone() {
        let bzlmod = slug_server_v2::BzlmodRequestInputs::from_normalized_with_registry_urls(
            &request.bzlmod_policy,
            &environment_policy,
            &request.lockfile_mode,
            &request.registry_urls,
        );
        let repository_environment =
            slug_server_v2::RepositoryEnvironmentRequestInputs::from_normalized(
                &repository_environment,
            );
        return run_daemon(
            &output_base,
            &workspace,
            request,
            output,
            bzlmod,
            repository_environment,
            startup,
        );
    }
    let archive_distdirs = match ArchiveDistdirPolicy::from_request_with_cache(
        &workspace,
        &request.distdirs,
        request.repository_cache.as_deref(),
    ) {
        Ok(policy) => policy,
        Err(error) => return emit_error(&error, "one-shot"),
    };
    let accepted = match startup
        .new_runtime(&workspace)
        .map_err(CqueryCommandError::infrastructure)
        .and_then(|runtime| {
            if request.slug_graph_receipt {
                runtime.require_cquery_bootstrap_graph_receipt(
                    &request.expression,
                    request.include_implicit,
                    request.include_tool,
                )?;
            }
            runtime.cquery_command_with_repository_environment_and_distdirs(
                &request.expression,
                request.include_implicit,
                request.include_tool,
                request.bzlmod_policy,
                environment_policy,
                request.lockfile_mode,
                &request.registry_urls,
                repository_environment,
                request.configuration_overlay.clone(),
                archive_distdirs,
            )
        }) {
        Ok(accepted) => accepted,
        Err(error) => {
            if let Some(stderr) = error.missing_stderr() {
                eprint!("{stderr}");
                return error.exit_code();
            }
            eprint!("{}", cquery_error_json(&error, "one-shot"));
            return error.exit_code();
        }
    };
    let formatter = matches!(&output, CqueryOutput::StarlarkFile { .. });
    let projected = accepted.project(|terminal| match terminal.as_ref() {
        Ok(evaluation) => match output {
            CqueryOutput::Label => TerminalOutput::new(0, evaluation.label_stdout(), String::new()),
            CqueryOutput::LabelKind => match evaluation.label_kind_stdout() {
                Ok(stdout) => TerminalOutput::new(0, stdout, String::new()),
                Err(error) => terminal_error(&error, "one-shot"),
            },
            CqueryOutput::StarlarkLabel => {
                TerminalOutput::new(0, evaluation.starlark_label_stdout(), String::new())
            }
            CqueryOutput::StarlarkFile { name, source } => {
                format_cquery_starlark_file(evaluation, &name, &source)
            }
            CqueryOutput::Graph => {
                let mut stderr = String::new();
                if request.slug_graph_receipt
                    && let Err(error) = evaluation.write_bootstrap_graph_receipt_stderr(&mut stderr)
                {
                    stderr.push_str(&cquery_error_json(&error, "one-shot"));
                    return TerminalOutput::new(error.exit_code(), String::new(), stderr);
                }
                TerminalOutput::new(0, evaluation.graph_stdout(), stderr)
            }
        },
        Err(error) => terminal_error(error, "one-shot"),
    });
    let published = if formatter {
        publish_cquery_starlark_file(projected)
    } else {
        projected.publish()
    };
    let (_terminal, exit_code, stdout, stderr) = published.into_parts();
    print!("{stdout}");
    if super::write_stderr(&stderr).is_err() {
        return 2;
    }
    exit_code
}

fn capture_output(mode: &CqueryOutputMode) -> Result<CqueryOutput, String> {
    Ok(match mode {
        CqueryOutputMode::Label => CqueryOutput::Label,
        CqueryOutputMode::LabelKind => CqueryOutput::LabelKind,
        CqueryOutputMode::StarlarkLabel => CqueryOutput::StarlarkLabel,
        CqueryOutputMode::StarlarkFile(path) => {
            let (name, source) = capture_cquery_starlark_file(Path::new(path))?;
            CqueryOutput::StarlarkFile { name, source }
        }
        CqueryOutputMode::Graph => CqueryOutput::Graph,
    })
}

fn run_daemon(
    output_base: &str,
    workspace: &std::path::Path,
    request: CqueryRequest,
    output: CqueryOutput,
    bzlmod: slug_server_v2::BzlmodRequestInputs,
    repository_environment: slug_server_v2::RepositoryEnvironmentRequestInputs,
    startup: RuntimeStartup,
) -> i32 {
    let output_base = std::path::Path::new(output_base);
    if let Err(error) = std::fs::create_dir_all(output_base) {
        return emit_error(&error.to_string(), "daemon");
    }
    let daemon = match startup.daemon_connection(output_base, workspace) {
        Ok(daemon) => daemon,
        Err(error) => return emit_error(&error.to_string(), "daemon"),
    };
    match daemon.send(slug_server_v2::DaemonRequest::Cquery(
        slug_server_v2::CqueryRequest {
            expression: request.expression,
            include_implicit: request.include_implicit,
            include_tool: request.include_tool,
            slug_graph_receipt: request.slug_graph_receipt,
            output,
            configuration_overlay: request.configuration_overlay,
            distdirs: request.distdirs,
            repository_cache: request.repository_cache,
            bzlmod,
            repository_environment,
        },
    )) {
        Ok(response) => {
            print!("{}", response.stdout);
            if super::write_stderr(&response.stderr).is_err() {
                return 2;
            }
            response.exit_code
        }
        Err(error) => emit_error(&error.to_string(), "daemon"),
    }
}

fn terminal_error(error: &CqueryCommandError, runtime_mode: &str) -> TerminalOutput {
    match error.missing_stderr() {
        Some(stderr) => TerminalOutput::new(error.exit_code(), String::new(), stderr),
        None => TerminalOutput::new(
            error.exit_code(),
            String::new(),
            cquery_error_json(error, runtime_mode),
        ),
    }
}

fn emit_error(message: &str, runtime_mode: &str) -> i32 {
    eprint!(
        "{{\"error\":\"cquery_runtime_error\",\"command\":\"cquery\",\"message\":\"{}\",\"runtime_mode\":\"{runtime_mode}\"}}\n",
        json_escape(message)
    );
    2
}

fn cquery_error_json(error: &CqueryCommandError, runtime_mode: &str) -> String {
    format!(
        "{{\"error\":\"cquery_runtime_error\",\"command\":\"cquery\",\"message\":\"{}\",\"runtime_mode\":\"{runtime_mode}\"}}\n",
        json_escape(&error.to_string())
    )
}
