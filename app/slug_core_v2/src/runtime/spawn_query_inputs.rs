//! Pure declared Spawn input traversal; no staging or execution authority.

use std::sync::Arc;

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::ArtifactInputs;
use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::RetainedArtifactInputs;
use slug_build_api_v2::RetainedSpawnInvocation;
use slug_build_api_v2::SpawnExecutable;
use slug_build_api_v2::SpawnSpec;

fn error(value: impl std::fmt::Display) -> Arc<str> {
    Arc::from(value.to_string())
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[repr(u32)]
pub(super) enum DeclaredInputSource {
    Direct = 1,
    Depset = 2,
    FilesToRun = 3,
    ExecutablePath = 4,
    Shell = 5,
    NativeProjection = 6,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DeclaredInput<'a> {
    pub(super) source: DeclaredInputSource,
    pub(super) source_ordinal: usize,
    /// None preserves an empty container or a non-artifact invocation.
    pub(super) artifact: Option<&'a AnalysisArtifact>,
    pub(super) provider_executable: bool,
    pub(super) provider_runfiles_tree: bool,
}

impl<'a> DeclaredInput<'a> {
    pub(super) fn new(
        source: DeclaredInputSource,
        source_ordinal: usize,
        artifact: Option<&'a AnalysisArtifact>,
    ) -> Self {
        Self {
            source,
            source_ordinal,
            artifact,
            provider_executable: false,
            provider_runfiles_tree: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum DeclaredSpawnRole {
    Input,
    Tool,
    Executable,
}

fn visit_provider(
    provider: &FilesToRunProvider,
    ordinal: usize,
    validate: bool,
    visitor: &mut impl FnMut(DeclaredInput<'_>),
) -> Result<(), Arc<str>> {
    let source = DeclaredInputSource::FilesToRun;
    let mut has_executable = provider.executable().is_none();
    let mut has_tree = provider.support.is_none();
    let mut empty = true;
    RetainedArtifactInputs::new(provider.files().clone())
        .map_err(error)?
        .visit(|artifact| {
            empty = false;
            let provider_executable = provider.executable() == Some(artifact);
            let provider_runfiles_tree = provider
                .support
                .as_ref()
                .is_some_and(|support| &support.tree == artifact);
            has_executable |= provider_executable;
            has_tree |= provider_runfiles_tree;
            visitor(DeclaredInput {
                provider_executable,
                provider_runfiles_tree,
                ..DeclaredInput::new(source, ordinal, Some(artifact))
            });
        })
        .map_err(error)?;
    if validate && (!has_executable || !has_tree) {
        return Err(error(
            "FilesToRun files omit its executable or runfiles tree",
        ));
    }
    if validate && provider.support.is_some() && provider.executable().is_none() {
        return Err(error("FilesToRun runfiles support has no executable"));
    }
    if empty {
        visitor(DeclaredInput::new(source, ordinal, None));
    }
    Ok(())
}

fn visit_source(
    input: &ArtifactInputSource,
    ordinal: usize,
    validate_provider: bool,
    visitor: &mut impl FnMut(DeclaredInput<'_>),
) -> Result<(), Arc<str>> {
    match input {
        ArtifactInputSource::Direct(artifact) => {
            visitor(DeclaredInput::new(
                DeclaredInputSource::Direct,
                ordinal,
                Some(artifact),
            ));
        }
        ArtifactInputSource::Depset(values) => {
            let source = DeclaredInputSource::Depset;
            let mut empty = true;
            values
                .visit(|artifact| {
                    empty = false;
                    visitor(DeclaredInput::new(source, ordinal, Some(artifact)));
                })
                .map_err(error)?;
            if empty {
                visitor(DeclaredInput::new(source, ordinal, None));
            }
        }
        ArtifactInputSource::FilesToRun(provider) => {
            visit_provider(provider, ordinal, validate_provider, visitor)?;
        }
    }
    Ok(())
}

/// Mirror ArtifactInputs::visit for callers whose retained roles use that
/// order and do not require Spawn's additional FilesToRun invariants.
pub(super) fn visit_declared_artifact_sources(
    inputs: &ArtifactInputs,
    mut visitor: impl FnMut(DeclaredInput<'_>),
) -> Result<(), Arc<str>> {
    for (ordinal, input) in inputs.sources().iter().enumerate() {
        visit_source(input, ordinal, false, &mut visitor)?;
    }
    Ok(())
}

/// Visit retained artifact leaves synchronously, keeping visitor loans local.
/// Virtual parameter files and File-valued Args are not declared input leaves.
pub(in crate::runtime) fn visit_declared_artifacts(
    spawn: &SpawnSpec,
    mut visitor: impl FnMut(&AnalysisArtifact),
) -> Result<(), Arc<str>> {
    visit_declared_spawn_inputs(spawn, |_, input| {
        if let Some(artifact) = input.artifact {
            visitor(artifact);
        }
    })
}

pub(super) fn visit_declared_spawn_inputs(
    spawn: &SpawnSpec,
    mut visitor: impl FnMut(DeclaredSpawnRole, DeclaredInput<'_>),
) -> Result<(), Arc<str>> {
    for (role, inputs) in [
        (DeclaredSpawnRole::Input, spawn.inputs()),
        (DeclaredSpawnRole::Tool, spawn.tools()),
    ] {
        let mut visit = |input: DeclaredInput<'_>| visitor(role, input);
        // Provider-first traversal preserves ordinary ordering and refusal
        // precedence. Ordinals still refer to the original source positions.
        for providers in [true, false] {
            for (ordinal, input) in inputs.sources().iter().enumerate() {
                if matches!(input, ArtifactInputSource::FilesToRun(_)) == providers {
                    visit_source(input, ordinal, true, &mut visit)?;
                }
            }
        }
    }

    let mut visit = |input: DeclaredInput<'_>| visitor(DeclaredSpawnRole::Executable, input);
    match spawn.invocation() {
        RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(artifact)) => {
            visit(DeclaredInput::new(
                DeclaredInputSource::Direct,
                0,
                Some(artifact),
            ));
        }
        RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(value)) => {
            visit_provider(value, 0, true, &mut visit)?;
            if value.executable().is_none() {
                return Err(error("source staging requires a declared executable"));
            }
        }
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(_)) => {
            visit(DeclaredInput::new(
                DeclaredInputSource::ExecutablePath,
                0,
                None,
            ));
        }
        RetainedSpawnInvocation::Shell { .. } => {
            visit(DeclaredInput::new(DeclaredInputSource::Shell, 0, None));
        }
    }
    Ok(())
}

#[test]
fn moving_same_declared_file_from_inputs_to_tools_changes_role_only() {
    use slug_build_api_v2::RetainedCommandLine;
    use slug_identity_v2::CanonicalLabel;

    let artifact = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:member").unwrap());
    let invocation =
        RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(artifact.clone()));
    let make_spawn = |tool| {
        let member = ArtifactInputs::new(vec![ArtifactInputSource::Direct(artifact.clone())]);
        let empty = ArtifactInputs::new(Vec::new());
        let (inputs, tools) = if tool {
            (empty, member)
        } else {
            (member, empty)
        };
        SpawnSpec::new(
            invocation.clone(),
            RetainedCommandLine::new(Vec::new()),
            inputs,
            tools,
            Vec::new(),
            None,
            Default::default(),
            Default::default(),
            "RoleProbe",
            None::<&str>,
        )
    };
    let inputs = make_spawn(false);
    let tools = make_spawn(true);
    let flattened = |spawn: &SpawnSpec| {
        let mut leaves = Vec::new();
        visit_declared_artifacts(spawn, |artifact| leaves.push(artifact.clone())).unwrap();
        leaves
    };
    let roles = |spawn: &SpawnSpec| {
        let mut roles = Vec::new();
        visit_declared_spawn_inputs(spawn, |role, input| {
            assert_eq!(input.artifact, Some(&artifact));
            roles.push((role, input.source, input.source_ordinal));
        })
        .unwrap();
        roles
    };
    assert_eq!(flattened(&inputs), flattened(&tools));
    assert_eq!(
        roles(&inputs),
        [
            (DeclaredSpawnRole::Input, DeclaredInputSource::Direct, 0),
            (
                DeclaredSpawnRole::Executable,
                DeclaredInputSource::Direct,
                0
            ),
        ]
    );
    assert_eq!(
        roles(&tools),
        [
            (DeclaredSpawnRole::Tool, DeclaredInputSource::Direct, 0),
            (
                DeclaredSpawnRole::Executable,
                DeclaredInputSource::Direct,
                0
            ),
        ]
    );
}
