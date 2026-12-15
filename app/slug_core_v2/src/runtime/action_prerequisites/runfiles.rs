//! Exact support validation at the existing prerequisite producer boundary.

use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::RetainedArtifactInputs;
use slug_build_api_v2::depset::DepsetTraversalError;
use slug_query_v2::receipt::{GraphReceiptError, GraphReceiptLimit};
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_build_api_v2::SpawnSpec;

use super::*;
use crate::runtime::dice::source_staging::visit_files_to_run;

pub(super) fn require_tree_producer<'a>(
    artifact: &AnalysisArtifact,
    action: &'a ConfiguredAction,
) -> Result<&'a Arc<RunfilesSupport>, Arc<str>> {
    let Some(RunfilesSupportActionSpec::RunfilesTree { support, output }) =
        action.runfiles_support_spec()
    else {
        return Err("unsupported runfiles tree producer family".into());
    };
    if support.manifest.is_none() || support.repo_mapping_manifest.is_none() {
        return Err(
            "runfiles tree support requires public and repository mapping manifests".into(),
        );
    }
    let AnalysisArtifact::Derived {
        owner,
        output: declared,
    } = artifact
    else {
        return Err("runfiles tree requires an exact generated artifact".into());
    };
    if artifact != &support.tree
        || declared != output
        || declared.kind() != ActionOutputKind::RunfilesTree
        || owner != &action.context().owner().artifact_owner()
        || action.outputs() != [output.clone()]
    {
        return Err("runfiles tree differs from its exact producer support".into());
    }
    Ok(support)
}


/// Select only the action families whose public Manifest and tree share a
/// physical replacement. The remaining two manifest writers are ordinary rows.
pub(in crate::runtime) fn coupled_publication_support(
    action: &ConfiguredAction,
) -> Result<Option<&Arc<RunfilesSupport>>, Arc<str>> {
    let Some(
        spec @ (RunfilesSupportActionSpec::SymlinkTree { .. }
        | RunfilesSupportActionSpec::RunfilesTree { .. }),
    ) = action.runfiles_support_spec()
    else {
        return Ok(None);
    };
    require_support_output(action, spec)?;
    Ok(Some(spec.support()))
}

pub(in crate::runtime) fn require_support_output(
    action: &ConfiguredAction,
    spec: &RunfilesSupportActionSpec,
) -> Result<(), Arc<str>> {
    let expected = match spec {
        RunfilesSupportActionSpec::RepoMappingManifest { support, .. } => {
            support.repo_mapping_manifest.as_ref()
        }
        RunfilesSupportActionSpec::SourceSymlinkManifest { support, .. } => {
            Some(&support.input_manifest)
        }
        RunfilesSupportActionSpec::SymlinkTree { support, .. } => support.manifest.as_ref(),
        RunfilesSupportActionSpec::RunfilesTree { support, .. } => Some(&support.tree),
    };
    if !matches!(expected, Some(AnalysisArtifact::Derived { owner, output })
        if owner == &action.context().owner().artifact_owner() && output == spec.output())
        || action.outputs() != [spec.output().clone()]
    {
        return Err("runfiles action does not produce its exact support artifact".into());
    }
    Ok(())
}

/// The coupled publication adds pre-obscuring constituents and the physical
/// tree. Prepared Build and bounded Aquery supply their own membership reader.
pub(in crate::runtime) fn visit_publication_members<S, E>(
    support: &RunfilesSupport,
    state: &mut S,
    visit_constituents: impl FnOnce(
        &mut S,
        &mut dyn FnMut(&mut S, &AnalysisArtifact) -> Result<(), E>,
    ) -> Result<(), E>,
    mut visit: impl FnMut(&mut S, &AnalysisArtifact) -> Result<(), E>,
) -> Result<(), E> {
    visit_constituents(state, &mut visit)?;
    visit(state, &support.tree)
}

/// Validate the four producers of a support group without observing any bytes.
pub(in crate::runtime) fn validate_support<'a>(
    action: &ConfiguredAction,
    support: &Arc<RunfilesSupport>,
    mut resolve: impl FnMut(&AnalysisArtifact) -> Result<&'a ConfiguredAction, Arc<str>>,
    same_support: impl Fn(&Arc<RunfilesSupport>, &Arc<RunfilesSupport>) -> bool,
) -> Result<(), Arc<str>> {
    let owner = action.context().owner();
    let expected_owner = owner.artifact_owner();
    let public = support
        .manifest
        .as_ref()
        .ok_or("runfiles public manifest is absent")?;
    let mapping = support
        .repo_mapping_manifest
        .as_ref()
        .ok_or("runfiles repository manifest is absent")?;
    let members = [&support.input_manifest, public, mapping, &support.tree];
    for (kind, artifact) in members.into_iter().enumerate() {
        let AnalysisArtifact::Derived {
            owner: actual_owner,
            output,
        } = artifact
        else {
            return Err("runfiles support artifact is not derived".into());
        };
        if actual_owner != &expected_owner
            || output.kind()
                != if kind == 3 {
                    ActionOutputKind::RunfilesTree
                } else {
                    ActionOutputKind::File
                }
        {
            return Err("runfiles support artifact owner or kind differs".into());
        }
        let candidate = resolve(artifact)?;
        if candidate.context().owner() != owner || candidate.outputs() != [output.clone()] {
            return Err("runfiles support producer is ambiguous".into());
        }
        let spec = candidate
            .runfiles_support_spec()
            .ok_or("runfiles artifact has the wrong producer family")?;
        let expected = matches!(
            (kind, spec),
            (0, RunfilesSupportActionSpec::SourceSymlinkManifest { .. })
                | (1, RunfilesSupportActionSpec::SymlinkTree { .. })
                | (2, RunfilesSupportActionSpec::RepoMappingManifest { .. })
                | (3, RunfilesSupportActionSpec::RunfilesTree { .. })
        );
        if !expected || !same_support(spec.support(), support) || spec.output() != output {
            return Err("runfiles artifacts do not share the exact retained support".into());
        }
    }
    let tree = support.tree.path();
    if public.path().strip_prefix(tree.as_ref()) != Some("/MANIFEST") {
        return Err("runfiles public manifest is outside its support tree".into());
    }
    Ok(())
}

fn validate_provider<'a, E>(
    provider: &FilesToRunProvider,
    resolve: impl FnOnce(&AnalysisArtifact) -> Result<&'a ConfiguredAction, E>,
    same_support: impl FnOnce(&Arc<RunfilesSupport>, &Arc<RunfilesSupport>) -> bool,
    contains: impl FnOnce(&RunfilesSupport, &AnalysisArtifact) -> Result<bool, E>,
    error: impl Fn(Arc<str>) -> E,
) -> Result<(), E> {
    let Some(support) = &provider.support else {
        return Ok(());
    };
    let retained = require_tree_producer(&support.tree, resolve(&support.tree)?).map_err(&error)?;
    if !same_support(support, retained) {
        return Err(error("FilesToRun support differs from its exact runfiles producer".into()));
    }
    let executable = provider
        .executable()
        .ok_or_else(|| error("FilesToRun runfiles support has no executable".into()))?;
    if !contains(support, executable)? {
        return Err(error("FilesToRun executable is absent from its runfiles support".into()));
    }
    Ok(())
}

pub(super) fn validate_providers<'a>(
    spawn: &SpawnSpec,
    resolve: impl Fn(&AnalysisArtifact) -> Result<&'a ConfiguredAction, Arc<str>>,
) -> Result<(), Arc<str>> {
    visit_files_to_run(spawn, |provider| {
        validate_provider(
            provider,
            &resolve,
            |support, retained| Arc::ptr_eq(support, retained) || support == retained,
            |support, executable| {
                let mut found = false;
                RetainedArtifactInputs::new(support.runfiles.files.clone())
                    .map_err(|error| Arc::<str>::from(error.to_string()))?
                    .visit(|artifact| found |= artifact == executable)
                    .map_err(|error| Arc::<str>::from(error.to_string()))?;
                Ok(found)
            },
            |error| error,
        )
    })
}

/// Admit already-selected Spawn provider bindings inside a bounded proof.
/// The ordinary lane still admits structurally equal independent support.
pub(in crate::runtime) fn validate_providers_charged<'a>(
    spawn: &SpawnSpec,
    resolve: impl Fn(&AnalysisArtifact) -> Result<&'a ConfiguredAction, GraphReceiptError>,
    mut charge: impl FnMut(usize, usize) -> Result<(), GraphReceiptError>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] completed: &mut [u32; 2],
) -> Result<(), GraphReceiptError> {
    const SUPPORT: GraphReceiptError = GraphReceiptError::Unsupported("FilesToRun prerequisite support");
    let shells = spawn.inputs().sources().len()
        .checked_add(spawn.tools().sources().len())
        .and_then(|sources| sources.checked_add(1))
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    charge(shells, 0)?;
    visit_files_to_run(spawn, |provider| {
        charge(1, 0)?;
        validate_provider(
            provider,
            &resolve,
            Arc::ptr_eq,
            |support, executable| {
                let inputs =
                    RetainedArtifactInputs::new(support.runfiles.files.clone()).map_err(|_| SUPPORT)?;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let mut singleton = false;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let result = inputs.contains_charged_observing_singleton(
                    executable, &mut charge, || SUPPORT, || singleton = true,
                );
                #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                let result = inputs.contains_charged(executable, &mut charge, || SUPPORT);
                let found = result.map_err(|error| match error {
                    DepsetTraversalError::Operation(error) => error,
                    _ => GraphReceiptError::Limit(GraphReceiptLimit::Bytes),
                })?;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                {
                    completed[usize::from(!singleton)] += 1;
                }
                Ok(found)
            },
            |_| SUPPORT,
        )
    })
}
