/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use slug_commands_v2::CommandKind;
use slug_commands_v2::QueryOutputFormat;
use slug_commands_v2::normalize_bzlmod_environment_value;
use slug_commands_v2::query::QueryRequest;
use slug_core_v2::error::json_escape;
use slug_core_v2::runtime::ArchiveDistdirPolicy;
use slug_core_v2::runtime::QueryError;
use slug_core_v2::runtime::QueryOutputCompletion;
use slug_core_v2::runtime::TerminalOutput;

use super::RuntimeStartup;

pub fn run(argv: Vec<String>) -> i32 {
    run_with_startup(argv, RuntimeStartup::Generic)
}

pub(super) fn run_with_startup(argv: Vec<String>, startup: RuntimeStartup) -> i32 {
    let workspace = match std::env::current_dir() {
        Ok(workspace) => workspace,
        Err(error) => return emit_error(7, &error.to_string(), "one-shot"),
    };
    let request = match QueryRequest::parse_at_workspace(&argv, &workspace) {
        Ok(request) => request,
        Err(error) => return super::emit_result(CommandKind::Query, argv, Err(error)),
    };
    let archive_distdirs = match ArchiveDistdirPolicy::from_request_with_cache(
        &workspace,
        &request.distdirs,
        request.repository_cache.as_deref(),
    ) {
        Ok(policy) => policy,
        Err(error) => return emit_error(2, &error, "one-shot"),
    };
    let repository_environment = match super::repository_environment::capture_repository_environment(
        &workspace,
        &request.repository_environment_overrides,
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => return super::emit_result(CommandKind::Query, argv, Err(error)),
    };
    let environment_value = match super::build::capture_bzlmod_allow_yanked_versions() {
        Ok(value) => value,
        Err(error) => return super::emit_result(CommandKind::Query, argv, Err(error)),
    };
    let environment_policy = match normalize_bzlmod_environment_value(environment_value.as_deref())
    {
        Ok(policy) => policy,
        Err(error) => return super::emit_result(CommandKind::Query, argv, Err(error)),
    };
    if let Some(output_base) = super::build::extract_output_base(&argv) {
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
        return run_daemon_query(
            &output_base,
            &workspace,
            request,
            bzlmod,
            repository_environment,
            startup,
        );
    }
    let completion = if request.slug_graph_receipt {
        QueryOutputCompletion::BootstrapDepsReceipt
    } else if request.output == QueryOutputFormat::LabelKind {
        QueryOutputCompletion::LabelKind
    } else {
        QueryOutputCompletion::Standard
    };
    let accepted = match startup
        .new_runtime(&workspace)
        .map_err(QueryError::evaluation)
        .and_then(|runtime| {
            runtime.query_command_with_repository_environment_and_distdirs(
                &request.expression,
                request.order,
                request.policy,
                request.bzlmod_policy,
                environment_policy,
                request.lockfile_mode,
                &request.registry_urls,
                repository_environment,
                completion,
                archive_distdirs,
            )
        }) {
        Ok(accepted) => accepted,
        Err(error) => return emit_query_error(&error, "one-shot"),
    };
    let published = accepted
        .project(|terminal| match terminal.as_ref() {
            Ok(output) => {
                let stderr = if request.slug_graph_receipt {
                    output.loading_graph_receipt_stderr()
                } else {
                    String::new()
                };
                let stdout = match request.output {
                    QueryOutputFormat::Text | QueryOutputFormat::Label => output.stdout(),
                    QueryOutputFormat::Graph => {
                        output.graph_stdout(request.graph_factored, request.order.is_full())
                    }
                    QueryOutputFormat::LabelKind => output.label_kind_stdout(),
                    QueryOutputFormat::Package => output.package_stdout(),
                    _ => unreachable!("query parser rejects deferred output formats"),
                };
                TerminalOutput::new(0, stdout, stderr)
            }
            Err(error) => TerminalOutput::new(
                error.exit_code,
                String::new(),
                query_error_json(error, "one-shot"),
            ),
        })
        .publish();
    let (_terminal, exit_code, stdout, stderr) = published.into_parts();
    if !stdout.is_empty() {
        print!("{stdout}");
    }
    if !stderr.is_empty() {
        if super::write_stderr(&stderr).is_err() {
            return 2;
        }
    }
    exit_code
}

fn run_daemon_query(
    output_base: &str,
    workspace: &std::path::Path,
    request: QueryRequest,
    bzlmod: slug_server_v2::BzlmodRequestInputs,
    repository_environment: slug_server_v2::RepositoryEnvironmentRequestInputs,
    startup: RuntimeStartup,
) -> i32 {
    let output_base = std::path::Path::new(output_base);
    if let Err(error) = std::fs::create_dir_all(output_base) {
        return emit_error(7, &error.to_string(), "daemon");
    }
    let daemon = match startup.daemon_connection(output_base, workspace) {
        Ok(daemon) => daemon,
        Err(error) => return emit_error(7, &error.to_string(), "daemon"),
    };
    let request = slug_server_v2::QueryRequest {
        expression: request.expression,
        order_output: request.order.to_string(),
        output: request.output.to_string(),
        graph_factored: request.graph_factored,
        slug_graph_receipt: request.slug_graph_receipt,
        strict_test_suite: request.policy.strict_test_suite,
        distdirs: request.distdirs,
        repository_cache: request.repository_cache,
        bzlmod,
        repository_environment,
    };
    match daemon.send(slug_server_v2::DaemonRequest::Query(request)) {
        Ok(response) => {
            if !response.stdout.is_empty() {
                print!("{}", response.stdout);
            }
            if !response.stderr.is_empty() {
                if super::write_stderr(&response.stderr).is_err() {
                    return 2;
                }
            }
            response.exit_code
        }
        Err(error) => emit_error(7, &error.to_string(), "daemon"),
    }
}

fn emit_error(exit_code: i32, message: &str, runtime_mode: &str) -> i32 {
    eprint!("{}", query_error_json_message(message, runtime_mode));
    exit_code
}

fn emit_query_error(error: &QueryError, runtime_mode: &str) -> i32 {
    eprint!("{}", query_error_json(error, runtime_mode));
    error.exit_code
}

fn query_error_json(error: &QueryError, runtime_mode: &str) -> String {
    let mut message = error.to_string();
    if error.needs_evaluation_context() {
        message.push_str("\nEvaluation of query");
    }
    query_error_json_message_with_kind(error.error_kind(), &message, runtime_mode)
}

fn query_error_json_message(message: &str, runtime_mode: &str) -> String {
    query_error_json_message_with_kind("query_error", message, runtime_mode)
}

fn query_error_json_message_with_kind(kind: &str, message: &str, runtime_mode: &str) -> String {
    format!(
        "{{\"error\":\"{}\",\"command\":\"query\",\"message\":\"{}\",\"runtime_mode\":\"{}\"}}\n",
        kind,
        json_escape(message),
        runtime_mode,
    )
}
