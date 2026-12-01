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
use slug_configuration_v2::CommandConfigurationOverlay;
use slug_identity_v2::TargetPattern;

use crate::common::CommandKind;
use crate::common::CommandParseError;
use crate::common::CommandPlaceholderError;
use crate::common::ParsedFlag;
use crate::common::RepositoryEnvironmentOverride;
use crate::common::archive_distdir_value;
use crate::common::archive_repository_cache_value;
use crate::common::bzlmod_command_policy;
use crate::common::bzlmod_command_policy_for_workspace;
use crate::common::bzlmod_lockfile_mode;
use crate::common::bzlmod_registry_urls;
use crate::common::command_configuration_occurrence;
use crate::common::parse_target_patterns;
use crate::common::repository_environment_overrides;
use crate::common::split_args;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildRequest {
    pub targets: Vec<TargetPattern>,
    pub flags: Vec<ParsedFlag>,
    pub configuration_overlay: CommandConfigurationOverlay,
    pub bzlmod_policy: BzlmodCommandPolicyKey,
    pub lockfile_mode: LockfileMode,
    pub registry_urls: Vec<String>,
    pub repository_environment_overrides: Vec<RepositoryEnvironmentOverride>,
    pub distdirs: Vec<String>,
    pub repository_cache: Option<String>,
}

impl BuildRequest {
    pub fn parse(args: &[impl AsRef<str>]) -> Result<Self, CommandParseError> {
        Self::parse_impl(args, None)
    }

    pub fn parse_at_workspace(
        args: &[impl AsRef<str>],
        workspace: &Path,
    ) -> Result<Self, CommandParseError> {
        Self::parse_impl(args, Some(workspace))
    }

    fn parse_impl(
        args: &[impl AsRef<str>],
        workspace: Option<&Path>,
    ) -> Result<Self, CommandParseError> {
        let parsed = split_args(args);
        let bzlmod_policy = match workspace {
            Some(workspace) => bzlmod_command_policy_for_workspace(&parsed.flags, workspace)?,
            None => bzlmod_command_policy(&parsed.flags)?,
        };
        let lockfile_mode = bzlmod_lockfile_mode(&parsed.flags)?;
        let registry_urls = bzlmod_registry_urls(&parsed.flags)?;
        let repository_environment_overrides = repository_environment_overrides(&parsed.flags)?;
        let (configuration_overlay, distdirs, repository_cache) =
            build_flag_admission(&parsed.flags)?;
        Ok(Self {
            targets: parse_target_patterns(CommandKind::Build, &parsed.positionals)?,
            flags: parsed.flags,
            configuration_overlay,
            bzlmod_policy,
            lockfile_mode,
            registry_urls,
            repository_environment_overrides,
            distdirs,
            repository_cache,
        })
    }

    pub const fn placeholder_error(&self) -> CommandPlaceholderError {
        CommandPlaceholderError::planned(
            CommandKind::Build,
            "Stage 6/7",
            "configured-target analysis and REAPI execution are not wired to the command runner yet",
        )
    }
}

/// Reject configuration-affecting flags until their typed structural
/// representation is admitted. This runs before the CLI selects one-shot or
/// daemon mode, so neither path can silently discard a configuration input.
fn build_flag_admission(
    flags: &[ParsedFlag],
) -> Result<(CommandConfigurationOverlay, Vec<String>, Option<String>), CommandParseError> {
    let mut configuration = Vec::new();
    let mut distdirs = Vec::new();
    let mut repository_cache = None;
    for flag in flags {
        if let Some(occurrence) = command_configuration_occurrence(flag)? {
            configuration.push(occurrence);
            continue;
        }
        match flag.name.as_str() {
            "distdir" => distdirs.push(archive_distdir_value(flag)?),
            "repository_cache" => repository_cache = archive_repository_cache_value(flag)?,
            "config" => {
                return Err(unsupported_build_flag(flag));
            }
            name if admitted_build_flag(name) => {}
            _ => return Err(unsupported_build_flag(flag)),
        }
    }
    Ok((configuration.into(), distdirs, repository_cache))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn configured_commands_admit_read_only_repository_cache_input() {
        use crate::aquery::AqueryRequest;
        use crate::cquery::CqueryRequest;

        let args = [
            "//pkg:probe",
            "--repository_cache=older",
            "--repository_cache=cache",
        ];
        let build = BuildRequest::parse(&args).unwrap();
        let cquery = CqueryRequest::parse(&args).unwrap();
        let aquery = AqueryRequest::parse(&args).unwrap();
        for cache in [
            build.repository_cache,
            cquery.repository_cache,
            aquery.repository_cache,
        ] {
            assert_eq!(cache.as_deref(), Some("cache"));
        }
        let disabled = CqueryRequest::parse(&[
            "//pkg:probe",
            "--repository_cache=cache",
            "--repository_cache=",
        ])
        .unwrap();
        assert!(disabled.repository_cache.is_none());
        assert!(BuildRequest::parse(&["//pkg:probe", "--repository_cache=bad\0path"]).is_err());
    }

    #[test]
    fn build_distdirs_keep_raw_order_outside_configuration() {
        let common = [
            "//pkg:probe",
            "--compilation_mode=opt",
            "--lockfile_mode=off",
        ];
        let baseline = BuildRequest::parse(&common).unwrap();
        let with_distdirs = BuildRequest::parse(&[
            common[0],
            "--distdir=relative",
            common[1],
            "--distdir=/absolute",
            common[2],
            "--distdir=relative",
        ])
        .unwrap();
        assert!(baseline.distdirs.is_empty());
        assert_eq!(
            with_distdirs.distdirs,
            ["relative", "/absolute", "relative"]
        );
        assert_eq!(
            baseline.configuration_overlay,
            with_distdirs.configuration_overlay
        );
        for invalid in ["--distdir", "--distdir="] {
            assert!(matches!(
                BuildRequest::parse(&["//pkg:probe", invalid]),
                Err(CommandParseError::InvalidFlagValue { flag, .. }) if flag == invalid
            ));
        }
    }
}

fn unsupported_build_flag(flag: &ParsedFlag) -> CommandParseError {
    CommandParseError::InvalidFlagValue {
        flag: flag.raw.clone(),
        message: "not supported by build".to_owned(),
    }
}

fn admitted_build_flag(name: &str) -> bool {
    matches!(
        name,
        // Bzlmod request inputs.
        "allow_yanked_versions"
            | "ignore_dev_dependency"
            | "noignore_dev_dependency"
            | "lockfile_mode"
            | "override_module"
            | "registry"
            | "repo_env"
            // UI and output-base controls.
            | "color"
            | "show_progress"
            | "noshow_progress"
            | "keep_going"
            | "output_base"
            // BEP controls.
            | "build_event_json_file"
            | "build_event_text_file"
            | "bes_backend"
            | "bes_results_url"
            // Remote execution/cache controls.
            | "remote_cache"
            | "remote_executor"
            | "remote_header"
            | "remote_instance_name"
            | "remote_timeout"
            | "remote_retries"
            | "remote_default_exec_properties"
    )
}
