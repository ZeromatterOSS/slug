//! Closure-owned typed Spawn serialization. This plan cannot authorize Execute.

use std::collections::BTreeMap;

use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ArgsDirectoryContext;
use slug_build_api_v2::ExpandedSpawnCommandLine;
use slug_build_api_v2::RetainedSpawnInvocation;
use slug_build_api_v2::actions::registry::validate_output;
use slug_core_v2::runtime::NativeSourceActionInputs;

use crate::ReapiActionIdentity;
use crate::ReapiCommand;
use crate::SourceInputReapiPlan;

#[derive(Debug, Clone)]
pub struct SourceSpawnReapiPlan {
    inputs: SourceInputReapiPlan,
    command: ReapiCommand,
    identity: ReapiActionIdentity,
}

impl SourceSpawnReapiPlan {
    /// Serialize the selected producer and its complete source-only input tree.
    /// Before future execution, the request must select an execution representative,
    /// establish completed verified staging and revalidate its full source frontier.
    pub fn from_native(
        prepared: NativeSourceActionInputs,
        remote_defaults: &BTreeMap<String, String>,
        args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
    ) -> Result<Self, String> {
        prepared.check_active().map_err(|e| e.to_string())?;
        let mut command = spawn_command(prepared.configured_action(), remote_defaults)?;
        let mut inputs = SourceInputReapiPlan::from_native(prepared, args_context)?;
        for output in command
            .output_files
            .iter()
            .chain(&command.output_directories)
        {
            for input in inputs.input_tree().entries() {
                if paths_conflict(output, input.path()) {
                    return Err(format!(
                        "Spawn REAPI output {output} conflicts with input {}",
                        input.path()
                    ));
                }
            }
        }
        command.argv = inputs.take_expanded_argv();
        let identity =
            ReapiActionIdentity::new(&command, inputs.input_tree().root_digest().clone(), None);
        Ok(Self {
            inputs,
            command,
            identity,
        })
    }

    pub fn inputs(&self) -> &SourceInputReapiPlan {
        &self.inputs
    }

    pub fn command(&self) -> &ReapiCommand {
        &self.command
    }

    pub fn identity(&self) -> &ReapiActionIdentity {
        &self.identity
    }
}

pub(crate) fn expand_spawn_command_line(
    action: &slug_analysis_v2::ConfiguredAction,
    args_context: &dyn ArgsDirectoryContext,
) -> Result<ExpandedSpawnCommandLine, String> {
    let spawn = action
        .spawn_spec()
        .ok_or("Spawn REAPI plan requires typed Spawn")?;
    let configuration = action
        .context()
        .owner()
        .configuration()
        .slug_configuration()
        .ok_or("Spawn REAPI plan requires a structural owner configuration")?;
    let limit = configuration
        .min_param_file_size()
        .map_err(|error| error.to_string())?;
    spawn
        .expand_param_files_with_context(args_context, limit)
        .map_err(|error| error.to_string())
}

/// Shared policy projection; argv is supplied by the single owned expansion.
pub(crate) fn spawn_command(
    action: &slug_analysis_v2::ConfiguredAction,
    remote_defaults: &BTreeMap<String, String>,
) -> Result<ReapiCommand, String> {
    let context = action.context();
    let platform_properties = configured_platform_properties(context, remote_defaults)?;
    if !action.exec_properties().is_empty() {
        return Err("Spawn REAPI plan rejects legacy action exec_properties".to_owned());
    }
    let spawn = action
        .spawn_spec()
        .ok_or("Spawn REAPI plan requires typed Spawn")?;
    if let RetainedSpawnInvocation::Shell {
        shell_executable, ..
    } = spawn.invocation()
        && shell_executable.as_str() != "/bin/bash"
    {
        return Err("Spawn REAPI Shell requires the admitted /bin/bash executable".to_owned());
    }
    if spawn.environment().inherited().iter().next().is_some() {
        return Err("Spawn REAPI plan requires resolved inherited environment".to_owned());
    }
    // This projection uses unmapped exec paths. The empty marker advertises
    // compatibility with path mapping and does not request scheduling policy.
    if spawn
        .execution_requirements()
        .iter()
        .any(|(name, value)| name != "supports-path-mapping" || !value.is_empty())
    {
        return Err("Spawn REAPI execution requirements are not admitted".to_owned());
    }
    let env = spawn
        .environment()
        .fixed()
        .iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let (output_files, output_directories) = output_paths(spawn.outputs())?;
    Ok(ReapiCommand {
        argv: Vec::new(),
        env,
        output_files,
        output_directories,
        platform_properties,
    })
}

pub(crate) fn configured_platform_properties(
    context: &slug_analysis_v2::ConfiguredActionOwnerContext,
    remote_defaults: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    if context.execution_platform().is_none() {
        return Err("Spawn REAPI plan requires a selected execution platform".to_owned());
    }
    let raw = context
        .raw_platform_fact()
        .ok_or("Spawn REAPI plan requires the raw platform fact")?;
    let effective = context
        .platform_fact()
        .ok_or("Spawn REAPI plan requires the effective platform fact")?;
    let mut platform_properties = if raw.exec_properties.is_empty() {
        remote_defaults.clone()
    } else {
        BTreeMap::new()
    };
    // PlatformUtils falls back to the raw platform when the combined map
    // is empty (for example, all raw properties belong to another group).
    let properties = if effective.exec_properties.is_empty() {
        &raw.exec_properties
    } else {
        &effective.exec_properties
    };
    platform_properties.extend(
        properties
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string())),
    );
    Ok(platform_properties)
}

fn output_paths(outputs: &[ActionOutput]) -> Result<(Vec<String>, Vec<String>), String> {
    if outputs.is_empty() {
        return Err("Spawn REAPI plan requires declared outputs".to_owned());
    }
    let mut files = Vec::new();
    let mut directories = Vec::new();
    for output in outputs {
        validate_output(output).map_err(|error| error.to_string())?;
        match output.kind() {
            ActionOutputKind::File => files.push(output.path().to_owned()),
            ActionOutputKind::Directory => directories.push(output.path().to_owned()),
            _ => return Err("Spawn REAPI plan requires regular files or directories".to_owned()),
        }
    }
    files.sort();
    directories.sort();
    Ok((files, directories))
}

fn paths_conflict(left: &str, right: &str) -> bool {
    left == right
        || left
            .strip_prefix(right)
            .is_some_and(|tail| tail.starts_with('/'))
        || right
            .strip_prefix(left)
            .is_some_and(|tail| tail.starts_with('/'))
}

#[cfg(test)]
mod tests;
