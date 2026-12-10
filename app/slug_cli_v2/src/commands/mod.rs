/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

pub mod aquery;
pub mod build;
pub mod cquery;
pub mod help;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod installed_daemon;
pub mod query;
mod repository_environment;
pub mod run;
pub mod test;
pub mod version;

use std::path::Path;
use std::path::PathBuf;

use slug_commands_v2::CommandKind;
use slug_commands_v2::CommandParseError;
use slug_commands_v2::CommandPlaceholderError;
use slug_core_v2::error::json_escape;
use slug_core_v2::runtime::ProcessHostOwner;
use slug_core_v2::runtime::WorkspaceRuntime;
use slug_reapi_v2::NativeSupportWorker;
use slug_server_v2::DaemonRequest;
use slug_server_v2::DaemonResponse;

enum DaemonConnection {
    Generic(PathBuf),
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    Managed(slug_server_v2::ManagedDaemonConnection),
}

impl DaemonConnection {
    fn send(self, request: DaemonRequest) -> anyhow::Result<DaemonResponse> {
        match self {
            Self::Generic(socket) => match request {
                DaemonRequest::Build(request) => {
                    slug_server_v2::send_build_request(&socket, &request)
                }
                DaemonRequest::Run(request) => slug_server_v2::send_run_request(&socket, &request),
                DaemonRequest::Query(request) => {
                    slug_server_v2::send_query_request(&socket, &request)
                }
                DaemonRequest::Aquery(request) => {
                    slug_server_v2::send_aquery_request(&socket, &request)
                }
                DaemonRequest::Cquery(request) => {
                    slug_server_v2::send_cquery_request(&socket, &request)
                }
            },
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Managed(connection) => connection.send(request),
        }
    }
}

#[derive(Clone)]
pub(crate) enum RuntimeStartup {
    Generic,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    Installed {
        helper: &'static [u8],
        assets: InstalledAssets,
    },
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Clone)]
pub(crate) enum InstalledAssets {
    Repository {
        admission: Option<&'static [u8]>,
    },
    Bootstrap {
        admission: &'static [u8],
        worker: NativeSupportWorker,
    },
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl InstalledAssets {
    fn worker(&self) -> Option<&NativeSupportWorker> {
        match self {
            Self::Repository { .. } => None,
            Self::Bootstrap { worker, .. } => Some(worker),
        }
    }

    fn managed_profile(
        &self,
        helper: &'static [u8],
    ) -> anyhow::Result<slug_server_v2::ManagedStartupProfile> {
        use slug_server_v2::ManagedStartupProfile;
        match self {
            Self::Repository { admission } => {
                ManagedStartupProfile::for_installed_image(helper, *admission)
            }
            Self::Bootstrap { admission, worker } => {
                ManagedStartupProfile::for_installed_bootstrap(helper, admission, worker.clone())
            }
        }
    }
}

impl RuntimeStartup {
    fn native_support_worker(&self) -> Option<&NativeSupportWorker> {
        match self {
            Self::Generic => None,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Installed { assets, .. } => assets.worker(),
        }
    }

    fn new_runtime(&self, workspace: &Path) -> Result<WorkspaceRuntime, String> {
        match self {
            Self::Generic => WorkspaceRuntime::new(workspace, ProcessHostOwner::native())
                .map_err(|error| error.to_string()),
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Installed { helper, assets } => match assets {
                InstalledAssets::Repository {
                    admission: Some(admission),
                } => WorkspaceRuntime::new_with_installed_repository_launcher_and_cquery_admission(
                    workspace, helper, admission,
                ),
                InstalledAssets::Repository { admission: None } => {
                    WorkspaceRuntime::new_with_installed_repository_launcher(workspace, helper)
                }
                InstalledAssets::Bootstrap { admission, .. } => {
                    WorkspaceRuntime::new_for_installed_bootstrap(workspace, helper, admission)
                }
            }
            .map_err(|error| format!("{error:#}")),
        }
    }

    fn daemon_connection(
        &self,
        output_base: &Path,
        _workspace: &Path,
    ) -> anyhow::Result<DaemonConnection> {
        // Keep an existing daemon's authority tied to its startup policy.
        match self {
            Self::Generic => {
                let socket = slug_server_v2::socket_path(output_base);
                if std::os::unix::net::UnixStream::connect(&socket).is_err() {
                    build::start_daemon(output_base)?;
                }
                Ok(DaemonConnection::Generic(socket))
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::Installed { helper, assets } => {
                installed_daemon::connect(output_base, _workspace, helper, assets)
                    .map(DaemonConnection::Managed)
            }
        }
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[test]
fn daemon_endpoints_are_partitioned_by_startup_policy() {
    let base = Path::new("/output");
    assert_ne!(
        installed_daemon::socket_path(base),
        slug_server_v2::socket_path(base)
    );
    assert_ne!(
        installed_daemon::pid_path(base),
        slug_server_v2::pid_path(base)
    );
}

/// Forward accepted event/terminal bytes without text conversion. A failed
/// partial write is an output failure; callers must not launch a run payload.
pub(crate) fn write_stderr(bytes: &[u8]) -> std::io::Result<()> {
    write_stderr_to(&mut std::io::stderr().lock(), bytes)
}
fn write_stderr_to(output: &mut impl std::io::Write, bytes: &[u8]) -> std::io::Result<()> {
    output.write_all(bytes)
}

pub fn dispatch<I, S>(args: I) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    dispatch_with_startup(args, RuntimeStartup::Generic)
}

pub(crate) fn dispatch_with_startup<I, S>(args: I, startup: RuntimeStartup) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut args: Vec<String> = args.into_iter().skip(1).map(Into::into).collect();
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    if let RuntimeStartup::Installed { helper, assets } = &startup
        && args
            .first()
            .is_some_and(|arg| arg == installed_daemon::CHILD_ROLE)
    {
        return serve_status(installed_daemon::child(&args[1..], helper, assets));
    }
    // Preserve the last complete output-base option, wherever it appears.
    let mut output_base = None;
    let mut expect_output_base = false;
    args.retain_mut(|arg| {
        if std::mem::take(&mut expect_output_base) {
            let mut value = std::mem::take(arg);
            value.insert_str(0, "--output_base=");
            output_base = Some(value);
            return false;
        }
        if arg == "--output_base" {
            expect_output_base = true;
            return false;
        }
        if arg.starts_with("--output_base=") {
            output_base = Some(std::mem::take(arg));
            return false;
        }
        true
    });
    if args.first().is_some_and(|f| f == "--serve") {
        return serve_daemon(&args[1..]);
    }
    let command = args.iter().position(|a| !a.starts_with('-'));
    let Some(command_idx) = command else {
        help::print_help();
        return 0;
    };
    let command = std::mem::take(&mut args[command_idx]);
    args.drain(..=command_idx);
    if let Some(output_base) = output_base {
        args.insert(0, output_base);
    }
    match command.as_str() {
        "help" | "--help" | "-h" => {
            help::print_help();
            0
        }
        "version" | "--version" => {
            version::print_version();
            0
        }
        "build" => build::run_with_startup(args, startup),
        "query" => query::run_with_startup(args, startup),
        "cquery" => cquery::run_with_startup(args, startup),
        "aquery" => aquery::run_with_startup(args, startup),
        "test" => test::run(args),
        "run" => run::run_with_startup(args, startup),
        other => {
            eprintln!(
                "{{\"error\":\"unknown_command\",\"command\":\"{}\",\"known_commands\":[\"version\",\"help\",\"build\",\"query\",\"cquery\",\"aquery\",\"test\",\"run\"]}}",
                json_escape(other)
            );
            2
        }
    }
}

fn emit_result(
    command: CommandKind,
    argv: Vec<String>,
    result: Result<CommandPlaceholderError, CommandParseError>,
) -> i32 {
    match result {
        Ok(error) => planned(error, argv),
        Err(error) => parse_error(command, error),
    }
}

fn planned(error: CommandPlaceholderError, argv: Vec<String>) -> i32 {
    let argv = argv
        .iter()
        .map(|arg| slug_commands_v2::redact_repository_environment_arg(arg))
        .map(|arg| format!("\"{}\"", json_escape(arg)))
        .collect::<Vec<_>>()
        .join(",");
    eprintln!(
        "{{\"error\":\"planned_placeholder\",\"command\":\"{}\",\"argv\":[{}],\"owner_stage\":\"{}\",\"reason\":\"{}\",\"runtime_mode\":\"one-shot\"}}",
        error.command,
        argv,
        json_escape(error.owner_stage),
        json_escape(error.reason),
    );
    2
}

fn parse_error(command: CommandKind, error: CommandParseError) -> i32 {
    eprintln!(
        "{{\"error\":\"command_parse_error\",\"command\":\"{}\",\"message\":\"{}\",\"runtime_mode\":\"one-shot\"}}",
        command,
        json_escape(&error.to_string()),
    );
    2
}

/// Enter daemon server mode. Parses `--socket` and `--workspace` from the
/// args, then blocks serving build requests on the Unix socket.
fn serve_daemon(args: &[String]) -> i32 {
    let mut socket = None;
    let mut workspace = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--socket=") {
            socket = Some(value);
        } else if arg == "--socket" {
            socket = iter.next().map(String::as_str);
        } else if let Some(value) = arg.strip_prefix("--workspace=") {
            workspace = Some(value);
        } else if arg == "--workspace" {
            workspace = iter.next().map(String::as_str);
        }
    }
    let (Some(socket), Some(workspace)) = (socket, workspace) else {
        eprintln!(
            "{{\"error\":\"daemon_args\",\"message\":\"--socket and --workspace are required for --serve mode\"}}"
        );
        return 2;
    };
    serve_status(slug_server_v2::serve(socket, workspace))
}

fn serve_status(result: anyhow::Result<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!(
                "{{\"error\":\"daemon_serve_error\",\"message\":\"{}\"}}",
                json_escape(&error.to_string())
            );
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_stderr_retries_partial_writes_and_propagates_delivery_failure() {
        struct Partial {
            bytes: Vec<u8>,
            fail_after: Option<usize>,
        }
        impl std::io::Write for Partial {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.fail_after == Some(self.bytes.len()) {
                    return Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
                }
                let count = bytes.len().min(1);
                self.bytes.extend_from_slice(&bytes[..count]);
                Ok(count)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut complete = Partial {
            bytes: Vec::new(),
            fail_after: None,
        };
        write_stderr_to(&mut complete, &[0xff, 0, 0x80]).unwrap();
        assert_eq!(complete.bytes, [0xff, 0, 0x80]);
        let mut failed = Partial {
            bytes: Vec::new(),
            fail_after: Some(1),
        };
        assert_eq!(
            write_stderr_to(&mut failed, &[0xff, 0]).unwrap_err().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert_eq!(failed.bytes, [0xff]);
    }

    #[test]
    fn unknown_command_is_structured() {
        let code = dispatch(["slug", "unknown"]);
        assert_eq!(code, 2);
    }
}
