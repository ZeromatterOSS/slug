//! Text projection of retained semantic actions, never an execution plan.
//!
//! Bazel 9.2 ActionGraphTextOutputFormatterCallback, AbstractAction,
//! CommandFailureUtils and ScriptUtil define the admitted Linux text fields.
//! Configuration/path domains remain Slug-native; Spawn ActionKey is deferred
//! to M9 and deliberately omitted. No query-specific retained string pool.

use std::borrow::Cow;
use std::fmt::Write;

use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredActionView;
use slug_analysis_v2::ConfiguredBuildInfoActionView;
use slug_analysis_v2::ConfiguredCppCompileActionView;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_analysis_v2::ConfiguredRunfilesSupportActionView;
use slug_analysis_v2::ConfiguredSolibActionView;
use slug_analysis_v2::ConfiguredSpawnActionView;
use slug_analysis_v2::ConfiguredSymlinkActionView;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_query_v2::AqueryMnemonicFilter;
use slug_query_v2::AqueryScope;
use slug_workspace_v2::NormalizedAbsolutePath;
use starlark_map::small_set::SmallSet;

use super::aquery_file_action_fields::FileActionFields;
use super::aquery_receipt::ActionFields;
use super::aquery_receipt::selected_bootstrap_rustc;
use super::aquery_receipt::selected_cache_rustc;
use super::build_info_aquery_text::append_build_info;
use super::cpp_compile_aquery_text::append_cpp_compile;
use super::dice::BuildCommandEvaluation;
use super::dice::ResolvedFileWriteSemanticView;
use super::dice::RunfilesManifestPaths;
use super::file_write_aquery_text::append_file_write_with_fields;
use super::file_write_aquery_text::aquery_label;
use super::file_write_aquery_text::validate_file_write_query_context;
use super::runfiles_support_aquery_text::append_runfiles_support_with_fields;
use super::solib_aquery_text::append_solib;
use super::spawn_query_inputs::DeclaredSpawnRole;
use super::spawn_query_inputs::visit_declared_spawn_inputs;
use super::symlink_aquery_text::append_symlink;

#[derive(Clone, Copy, Default)]
pub struct AqueryTextOptions<'a> {
    pub mnemonic_filter: Option<&'a AqueryMnemonicFilter>,
    pub include_file_write_contents: bool,
}

impl AqueryTextOptions<'_> {
    fn selects_mnemonic(self, mnemonic: &str) -> bool {
        self.mnemonic_filter
            .is_none_or(|filter| filter.is_match(mnemonic))
    }

    pub(super) fn may_include_source_manifest(self) -> bool {
        self.include_file_write_contents && self.selects_mnemonic("SourceSymlinkManifest")
    }
}

pub(super) fn selected_source_manifests(
    evaluation: &BuildCommandEvaluation,
    scope: AqueryScope,
) -> Result<Vec<&RunfilesSupport>, String> {
    let mut selected = Vec::new();
    visit_owners(evaluation, scope, |owner| {
        selected.extend(owner.actions().iter().filter_map(|action| {
            match action.runfiles_support_spec() {
                Some(RunfilesSupportActionSpec::SourceSymlinkManifest { support, .. }) => {
                    Some(support.as_ref())
                }
                _ => None,
            }
        }));
        Ok(())
    })?;
    Ok(selected)
}

/// Only final command text is owned beyond one action's projection scratch.
/// Unsupported families fail the complete command; no partial output escapes.
pub fn format_aquery_text_output_for_scope(
    evaluation: &BuildCommandEvaluation,
    scope: AqueryScope,
) -> Result<String, String> {
    format_aquery_text_output_for_scope_with_context(
        evaluation,
        scope,
        &slug_build_api_v2::NoopArgsDirectoryContext,
    )
}

/// Render using the current query consumer's cancellation and directory capability.
pub fn format_aquery_text_output_for_scope_with_context(
    evaluation: &BuildCommandEvaluation,
    scope: AqueryScope,
    args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
) -> Result<String, String> {
    render_aquery_text(
        evaluation,
        scope,
        AqueryTextOptions::default(),
        args_context,
        None,
    )
}

/// Select by the mnemonic shown in action-query text.
pub fn format_aquery_text_output_for_scope_with_mnemonic_filter(
    evaluation: &BuildCommandEvaluation,
    scope: AqueryScope,
    filter: Option<&AqueryMnemonicFilter>,
) -> Result<String, String> {
    format_aquery_text_output_for_scope_with_options(
        evaluation,
        scope,
        AqueryTextOptions {
            mnemonic_filter: filter,
            ..Default::default()
        },
    )
}

pub fn format_aquery_text_output_for_scope_with_options(
    evaluation: &BuildCommandEvaluation,
    scope: AqueryScope,
    options: AqueryTextOptions<'_>,
) -> Result<String, String> {
    render_aquery_text(
        evaluation,
        scope,
        options,
        &slug_build_api_v2::NoopArgsDirectoryContext,
        None,
    )
}

pub(super) fn render_aquery_text(
    evaluation: &BuildCommandEvaluation,
    scope: AqueryScope,
    options: AqueryTextOptions<'_>,
    args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
    manifest_paths: Option<&RunfilesManifestPaths<'_>>,
) -> Result<String, String> {
    render_aquery_text_with_fields(
        evaluation,
        scope,
        options,
        args_context,
        manifest_paths,
        None,
    )
}

pub(super) fn render_aquery_text_with_fields(
    evaluation: &BuildCommandEvaluation,
    scope: AqueryScope,
    options: AqueryTextOptions<'_>,
    args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
    manifest_paths: Option<&RunfilesManifestPaths<'_>>,
    mut fields: Option<&mut ActionFields<'_>>,
) -> Result<String, String> {
    let selected = |action: &&ConfiguredAction| options.selects_mnemonic(text_mnemonic(action));
    // Preserve the old FileWrite guard-before-render error priority across all
    // selected owners. A bounded receipt reports several failures from the
    // same borrowed validation pass without rendering a refused graph.
    let mut refusals = ValidationRefusals::default();
    visit_owners(evaluation, scope, |owner| {
        for action in owner.actions().iter().filter(&selected) {
            if let Err(reason) = validate_action(action, evaluation.workspace()) {
                if fields.is_none() {
                    return Err(reason.to_owned());
                }
                refusals.record(reason);
            }
        }
        Ok(())
    })?;
    refusals.finish()?;
    let mut output = String::new();
    visit_owners(evaluation, scope, |owner| {
        append_actions(
            &mut output,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            owner.providers(),
            owner.actions().iter().filter(&selected),
            evaluation.workspace(),
            args_context,
            options.include_file_write_contents,
            manifest_paths,
            fields.as_deref_mut(),
        )
    })?;
    if output.is_empty() && options.mnemonic_filter.is_none() {
        return Err("FileWrite aquery text requires at least one resolved action".into());
    }
    Ok(output)
}

pub(super) fn text_mnemonic(action: &ConfiguredAction) -> &str {
    if matches!(action.kind(), ActionKind::Write { .. }) {
        "FileWrite"
    } else if let Some(spec) = action.symlink_spec() {
        ConfiguredSymlinkActionView::mnemonic_for_spec(spec)
    } else {
        action.mnemonic()
    }
}

fn visit_owners<'a>(
    evaluation: &'a BuildCommandEvaluation,
    scope: AqueryScope,
    mut visitor: impl FnMut(&'a ConfiguredNodeResult) -> Result<(), String>,
) -> Result<(), String> {
    match scope {
        AqueryScope::Literal => visitor(evaluation.sole_requested_analysis()?),
        AqueryScope::Deps => {
            for owner in evaluation.analyses() {
                visitor(owner)?;
            }
            Ok(())
        }
    }
}

#[derive(Default)]
struct ValidationRefusals {
    actions: usize,
    reasons: [Option<&'static str>; 4],
}

impl ValidationRefusals {
    fn record(&mut self, reason: &'static str) {
        self.actions += 1;
        if !self.reasons.contains(&Some(reason))
            && let Some(slot) = self.reasons.iter_mut().find(|slot| slot.is_none())
        {
            *slot = Some(reason);
        }
    }

    fn finish(self) -> Result<(), String> {
        if self.actions == 0 {
            return Ok(());
        }
        let reasons = self.reasons.into_iter().flatten().collect::<Vec<_>>();
        Err(format!(
            "configured action validation refused {} actions ({})",
            self.actions,
            reasons.join(" | ")
        ))
    }
}

fn validate_action(
    action: &ConfiguredAction,
    workspace: &NormalizedAbsolutePath,
) -> Result<(), &'static str> {
    if matches!(action.kind(), ActionKind::Write { .. }) {
        validate_file_write_query_context(&ConfiguredActionView::from_configured_action(action)?)?;
    } else if action.symlink_spec().is_some() {
        ConfiguredSymlinkActionView::from_configured_action(action)?;
    } else if action.runfiles_support_spec().is_some() {
        ConfiguredRunfilesSupportActionView::from_configured_action(action)?;
    } else if action.solib_symlink_spec().is_some() {
        ConfiguredSolibActionView::from_configured_action(action)?;
    } else if action.build_info_transform_spec().is_some() {
        ConfiguredBuildInfoActionView::from_configured_action(action, workspace)?;
    } else if action.cpp_compile_spec().is_some() {
        ConfiguredCppCompileActionView::from_configured_action(action)?;
    } else {
        ConfiguredSpawnActionView::from_configured_action(action)?;
    }
    Ok(())
}

#[test]
fn validation_refusals_keep_first_distinct_reasons_within_the_cap() {
    assert!(ValidationRefusals::default().finish().is_ok());
    let mut refusals = ValidationRefusals::default();
    for reason in ["one", "one", "two", "three", "four", "five"] {
        refusals.record(reason);
    }
    assert_eq!(
        refusals.finish().unwrap_err(),
        "configured action validation refused 6 actions (one | two | three | four)"
    );
}

fn append_actions<'a>(
    output: &mut String,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    providers: &slug_build_api_v2::ProviderCollection,
    actions: impl Iterator<Item = &'a ConfiguredAction>,
    workspace: &NormalizedAbsolutePath,
    args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
    include_file_write_contents: bool,
    manifest_paths: Option<&RunfilesManifestPaths<'_>>,
    mut fields: Option<&mut ActionFields<'_>>,
) -> Result<(), String> {
    for action in actions {
        if matches!(action.kind(), ActionKind::Write { .. }) {
            let view = ResolvedFileWriteSemanticView::from_configured_action(
                ConfiguredActionView::from_configured_action(action)?,
            );
            append_file_write_with_fields(
                output,
                &view,
                include_file_write_contents,
                fields.as_deref_mut(),
            )?;
            output.push_str("\n\n");
        } else if action.symlink_spec().is_some() {
            let view = ConfiguredSymlinkActionView::from_configured_action(action)?;
            append_symlink(output, view)?;
            if let Some(fields) = fields.as_deref_mut() {
                fields.file(FileActionFields::Symlink(view.spec()));
            }
        } else if action.runfiles_support_spec().is_some() {
            append_runfiles_support_with_fields(
                output,
                ConfiguredRunfilesSupportActionView::from_configured_action(action)?,
                include_file_write_contents,
                manifest_paths,
                fields.as_deref_mut(),
            )?;
        } else if action.solib_symlink_spec().is_some() {
            append_solib(
                output,
                ConfiguredSolibActionView::from_configured_action(action)?,
            )?;
            if let Some(fields) = fields.as_deref_mut() {
                fields.file(FileActionFields::Solib);
            }
        } else if action.build_info_transform_spec().is_some() {
            let view = ConfiguredBuildInfoActionView::from_configured_action(action, workspace)?;
            append_build_info(output, view)?;
            if let Some(fields) = fields.as_deref_mut() {
                fields.file(FileActionFields::BuildInfo(view));
            }
        } else if action.cpp_compile_spec().is_some() {
            append_cpp_compile(
                output,
                ConfiguredCppCompileActionView::from_configured_action(action)?,
                fields.as_deref_mut(),
            )?;
        } else {
            append_spawn(
                output,
                ConfiguredSpawnActionView::from_configured_action(action)?,
                args_context,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                fields.as_deref_mut().map(|fields| (fields, providers)),
                #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                fields.as_deref_mut(),
            )?;
        }
    }
    Ok(())
}

fn append_spawn(
    output: &mut String,
    view: ConfiguredSpawnActionView<'_>,
    args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fields: Option<(&mut ActionFields<'_>, &slug_build_api_v2::ProviderCollection)>,
    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
    fields: Option<&mut ActionFields<'_>>,
) -> Result<(), String> {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let (fields, providers) = fields.unzip();
    if cfg!(windows) {
        return Err("Spawn aquery Windows command text is not admitted".into());
    }
    let action = view.action();
    let spawn = view.spec();
    let owner = action.context().owner();
    let configuration = owner
        .configuration()
        .slug_configuration()
        .ok_or("Spawn aquery text rejects legacy configuration")?;
    let configuration_token = configuration.projection().display_token();
    let target = aquery_label(owner.label());
    let platform = aquery_label(view.execution_platform().label());

    let mut outputs = Vec::with_capacity(spawn.outputs().len());
    for artifact in spawn.outputs() {
        let path = match artifact.kind() {
            ActionOutputKind::Directory => {
                Cow::Owned(format!("{} (TreeArtifact)", artifact.path()))
            }
            ActionOutputKind::File | ActionOutputKind::Symlink => Cow::Borrowed(artifact.path()),
            ActionOutputKind::RunfilesTree => {
                return Err("Spawn aquery runfiles-tree output is not admitted".into());
            }
        };
        outputs.push(match path {
            Cow::Borrowed(path) => escaped_unicode(path),
            Cow::Owned(path) => {
                if path.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
                    Cow::Owned(path)
                } else {
                    Cow::Owned(escaped_unicode(&path).into_owned())
                }
            }
        });
    }
    outputs.sort_unstable();

    let primary = &spawn.outputs()[0];
    let mut progress = match spawn.progress_message() {
        Some(message) => Cow::Borrowed(message),
        None => Cow::Owned(format!(
            "{} {}",
            spawn.mnemonic(),
            primary.root_relative_path()
        )),
    };
    // AbstractAction replaces these sequentially, not in a template parser.
    for (placeholder, replacement) in [
        ("%{label}", target.as_str()),
        ("%{output}", primary.root_relative_path()),
    ] {
        if progress.contains(placeholder) {
            progress = Cow::Owned(progress.replace(placeholder, replacement));
        }
    }
    if progress.contains("%{input}") {
        return Err(
            "Spawn aquery progress input requires an original-primary-input producer".into(),
        );
    }
    write!(output, "action '{progress}").unwrap();
    if owner.configuration().kind() == ConfigurationKind::Exec {
        output.push_str(" [for tool]");
    }
    writeln!(output, "'\n  Mnemonic: {}\n  Target: {target}\n  Configuration: {}\n  Execution platform: {platform}", spawn.mnemonic(), configuration_token).unwrap();
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let mut fields = fields;
    append_inputs(output, spawn, |_| {})?;
    append_list(output, "Outputs", &outputs);
    drop(outputs);

    append_environment(output, spawn.environment());

    let selected_rustc = fields.is_some() && selected_bootstrap_rustc(owner, spawn);
    let selected_cache = fields.is_some() && selected_cache_rustc(owner, spawn);
    // allArguments query expansion, not execution's spilled argv/virtual files.
    // Drop the complete rendered argv at the end of this action, not command.
    {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let selected_calls = fields
            .as_ref()
            .and_then(|fields| fields.rustc_call_range.as_ref()?.coordinates(action));
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let wrapper_calls = fields
            .as_ref()
            .and_then(|fields| fields.rustc_wrapper.as_ref()?.coordinates(action));
        // Never replace a selected cache or mapper observation. The family
        // probe borrows only this action until its single ordinary render ends.
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut family_probe = fields
            .as_ref()
            .filter(|_| selected_calls.is_none() && wrapper_calls.is_none())
            .and_then(|fields| fields.prepare_family_rustc(action, providers?));
        let offset_storage = fields.as_ref().and_then(|fields| {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let ends = fields.spawn_segment_ends(
                spawn,
                selected_rustc,
                selected_cache,
                selected_calls.is_some() || wrapper_calls.is_some() || fields.wants_rustc_family(),
            );
            #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
            let ends = fields.spawn_segment_ends(spawn, selected_rustc, selected_cache);
            ends
        });
        let render_error = |error| format!("{} {target}: {error}", spawn.mnemonic());
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut call_ranges = super::aquery_receipt::RustcObservedCallRanges::default();
        let observed = offset_storage
            .map(|ends| {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(calls) = selected_calls
                    && let Some(fields) = fields.as_deref_mut()
                {
                    let calls = calls.as_slice();
                    return spawn.observe_unspilled_argv_mapped_calls(
                        args_context,
                        ends,
                        calls,
                        &mut call_ranges[..calls.len()],
                        |slot, inputs, outputs| fields.rustc_mapped_batch(calls[slot], inputs, outputs),
                    );
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(calls) = wrapper_calls
                    && let Some(fields) = fields.as_deref_mut()
                {
                    let calls = calls.as_slice();
                    return spawn.observe_unspilled_argv_calls_with_files(
                        args_context, ends, calls, &mut call_ranges[..calls.len()], |_, _, _| {},
                        (0, |file: &slug_build_api_v2::AnalysisArtifact| fields.rustc_wrapper_file(file)),
                    );
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(Ok(probe)) = &mut family_probe {
                    let (selected, slot) = probe.selection();
                    let calls = selected.as_slice();
                    if let Some(slot) = slot {
                        return spawn.observe_unspilled_argv_calls_with_files(
                            args_context, ends, calls, &mut call_ranges[..calls.len()], |_, _, _| {},
                            (slot, |file: &slug_build_api_v2::AnalysisArtifact| probe.visit(file)),
                        );
                    }
                    return spawn.observe_unspilled_argv_mapped_calls(
                        args_context, ends, calls, &mut call_ranges[..calls.len()],
                        |slot, inputs, outputs| probe.mapped(calls[slot], inputs, outputs),
                    );
                }
                spawn.observe_unspilled_argv(args_context, ends)
            })
            .transpose()
            .map_err(render_error)?;
        let ordinary;
        let argv = if let Some(observed) = &observed {
            observed.argv()
        } else {
            ordinary = spawn
                .render_argv_with_context(args_context)
                .map_err(render_error)?;
            &ordinary
        };
        append_command_line(
            output,
            &configuration_token,
            &platform,
            argv.iter().map(|argument| argument.as_str()),
        );
        if let Some(fields) = fields {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if wrapper_calls.is_some() {
                fields.capture_rustc_wrapper(action, observed.as_ref(), std::mem::take(&mut call_ranges));
            }
            if selected_cache {
                fields.observe_cache_rustc(spawn, argv, observed.as_ref());
            }
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            fields.observe_family_spawn(action, argv, observed.as_ref(), family_probe, &call_ranges);
            fields.spawn(
                spawn,
                argv,
                observed.as_ref(),
                configuration.min_param_file_size().ok(),
                selected_rustc,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                selected_calls.map(|_| (action, call_ranges)),
            );
        }
    }
    append_execution_info(output, spawn.execution_requirements().iter());
    output.push('\n');
    Ok(())
}

pub(super) fn append_command_line<'a>(
    output: &mut String,
    configuration: &str,
    platform: &str,
    arguments: impl Iterator<Item = &'a str>,
) {
    output.push_str("  Command Line: (exec ");
    for (index, argument) in arguments.enumerate() {
        if index != 0 {
            output.push_str(" \\\n    ");
        }
        append_shell_escaped(output, &escaped_unicode(argument));
    }
    writeln!(
        output,
        ")\n# Configuration: {configuration}\n# Execution platform: {platform}"
    )
    .unwrap();
}

pub(super) fn append_environment(
    output: &mut String,
    environment: &slug_configuration_v2::RetainedActionEnvironment,
) {
    let mut environment: Vec<_> = environment
        .fixed()
        .iter()
        .map(|(key, value)| {
            let mut field = String::with_capacity(key.len() + 1 + value.len());
            append_unicode(&mut field, key);
            field.push('=');
            append_unicode(&mut field, value);
            field
        })
        .collect();
    environment.sort_unstable();
    if !environment.is_empty() {
        append_list(output, "Environment", &environment);
    }

    drop(environment);
}

pub(super) fn append_execution_info<'a>(
    output: &mut String,
    entries: impl Iterator<Item = (&'a str, &'a str)>,
) {
    let mut requirements: Vec<_> = entries.collect();
    requirements
        .sort_unstable_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
    if !requirements.is_empty() {
        output.push_str("  ExecutionInfo: {");
        for (index, (key, value)) in requirements.iter().enumerate() {
            if index != 0 {
                output.push_str(", ");
            }
            append_shell_escaped(output, key);
            output.push_str(": ");
            append_shell_escaped(output, value);
        }
        output.push_str("}\n");
    }
}

fn append_inputs(
    output: &mut String,
    spawn: &slug_build_api_v2::SpawnSpec,
    mut observe_input: impl FnMut(&slug_build_api_v2::AnalysisArtifact),
) -> Result<(), &'static str> {
    let mut inputs = SmallSet::new();
    visit_declared_spawn_inputs(spawn, |role, input| {
        let Some(artifact) = input.artifact else { return; };
        if matches!(role, DeclaredSpawnRole::Input) {
            observe_input(artifact);
        }
        // Preserve artifact identity before display projection. Source keys
        // own labels; copy only distinct keys, and release all after this field.
        // Derived/workspace-status keys share their existing retained storage.
        if !inputs.contains(artifact) {
            inputs.insert(artifact.clone());
        }
    })
    .map_err(|_| "Spawn aquery requires complete declared artifact inputs")?;
    let paths: Vec<_> = inputs.iter().map(|artifact| artifact.path()).collect();
    let mut input_text: Vec<_> = paths.iter().map(|path| escaped_unicode(path)).collect();
    input_text.sort_unstable();
    append_list(output, "Inputs", &input_text);
    Ok(())
}

pub(super) fn append_list(output: &mut String, field: &str, values: &[impl AsRef<str>]) {
    write!(output, "  {field}: [").unwrap();
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            output.push_str(", ");
        }
        output.push_str(value.as_ref());
    }
    output.push_str("]\n");
}

pub(super) fn escaped_unicode(value: &str) -> Cow<'_, str> {
    if value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return Cow::Borrowed(value);
    }
    let mut output = String::with_capacity(value.len());
    append_unicode(&mut output, value);
    Cow::Owned(output)
}

fn append_unicode(output: &mut String, value: &str) {
    for character in value.chars() {
        if (' '..='~').contains(&character) {
            output.push(character);
        } else if u32::from(character) <= 0xffff {
            write!(output, "\\u{:04X}", u32::from(character)).unwrap();
        } else {
            write!(output, "\\U{:08X}", u32::from(character)).unwrap();
        }
    }
}

fn append_shell_escaped(output: &mut String, value: &str) {
    if !value.is_empty()
        && value.chars().enumerate().all(|(index, character)| {
            character.is_ascii_alphanumeric()
                || "@%-_+:,./".contains(character)
                || (character == '~' && index != 0)
        })
    {
        output.push_str(value);
    } else {
        output.push('\'');
        for character in value.chars() {
            if character == '\'' {
                output.push_str("'\\''");
            } else {
                output.push(character);
            }
        }
        output.push('\'');
    }
}

#[cfg(test)]
#[path = "aquery_text/args_error_tests.rs"]
mod args_error_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_inputs_dedup_identity_before_equal_path_display() {
        use slug_build_api_v2::AnalysisArtifact;
        use slug_build_api_v2::ArtifactInputSource;
        use slug_build_api_v2::ArtifactInputs;
        use slug_build_api_v2::RetainedCommandLine;
        use slug_build_api_v2::RetainedSpawnInvocation;
        use slug_build_api_v2::SpawnSpec;
        use slug_configuration_v2::CanonicalStringMap;
        use slug_configuration_v2::RetainedActionEnvironment;
        use slug_identity_v2::CanonicalLabel;
        let first = AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg:a/b").unwrap());
        let second = AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg/a:b").unwrap());
        assert_ne!(first, second);
        assert_eq!(first.path(), second.path());
        let spawn = SpawnSpec::new(
            RetainedSpawnInvocation::Shell {
                shell_executable: "/bin/bash".into(),
                command: "true".into(),
                pad_dollar_zero: false,
            },
            RetainedCommandLine::new(Vec::new()),
            ArtifactInputs::new(vec![
                ArtifactInputSource::Direct(first.clone()),
                ArtifactInputSource::Direct(first.clone()),
            ]),
            ArtifactInputs::new(vec![ArtifactInputSource::Direct(second)]),
            Vec::new(),
            None,
            RetainedActionEnvironment::default(),
            CanonicalStringMap::default(),
            "Spawn",
            None::<String>,
        );
        let mut text = String::new();
        let mut observed = Vec::new();
        append_inputs(&mut text, &spawn, |artifact| observed.push(artifact.clone())).unwrap();
        assert_eq!(observed, [first.clone(), first]);
        assert_eq!(text, "  Inputs: [pkg/a/b, pkg/a/b]\n");
    }

    #[test]
    fn pinned_bazel_unicode_then_shell_bytes() {
        let mut output = String::new();
        for value in [
            "",
            "safe@%_-+:,./",
            "~first",
            "x~later",
            "quote'with space",
            "line\nλ😀\\",
        ] {
            if !output.is_empty() {
                output.push('|');
            }
            append_shell_escaped(&mut output, &escaped_unicode(value));
        }
        assert_eq!(
            output,
            "''|safe@%_-+:,./|'~first'|x~later|'quote'\\''with space'|'line\\u000A\\u03BB\\U0001F600\\'"
        );
        assert!(matches!(escaped_unicode("ordinary[]'\\"), Cow::Borrowed(_)));
    }

    #[test]
    fn fields_sort_after_unicode_escape_and_execution_info_keeps_raw_values() {
        let mut fields = [
            escaped_unicode("z"),
            escaped_unicode("λ"),
            escaped_unicode("a"),
        ];
        fields.sort_unstable();
        let mut output = String::new();
        append_list(&mut output, "Inputs", &fields);
        assert_eq!(output, "  Inputs: [\\u03BB, a, z]\n");
        output.clear();
        append_shell_escaped(&mut output, "λ\n'");
        assert_eq!(output, "'λ\n'\\'''");
    }
}
