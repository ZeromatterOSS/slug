//! Exact support validation at the existing prerequisite producer boundary.

use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::RetainedArtifactInputs;
use slug_build_api_v2::RunfilesSupport;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::depset::DepsetTraversalError;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;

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

const PUBLIC_MANIFEST_SUFFIX: &str = "/MANIFEST";

#[derive(Clone, Copy)]
struct SupportMember<'a> {
    artifact: &'a AnalysisArtifact,
    owner: &'a AnalysisConfiguredTargetKey,
    output: &'a ActionOutput,
}

fn support_member(
    artifact: &AnalysisArtifact,
    expected: ActionOutputKind,
) -> Result<SupportMember<'_>, &'static str> {
    let AnalysisArtifact::Derived { owner, output } = artifact else {
        return Err("runfiles support artifact is not derived");
    };
    if output.kind() != expected {
        return Err("runfiles support artifact owner or kind differs");
    }
    Ok(SupportMember {
        artifact,
        owner,
        output,
    })
}

fn support_members(support: &RunfilesSupport) -> Result<[SupportMember<'_>; 4], &'static str> {
    let public = support
        .manifest
        .as_ref()
        .ok_or("runfiles public manifest is absent")?;
    let mapping = support
        .repo_mapping_manifest
        .as_ref()
        .ok_or("runfiles repository manifest is absent")?;
    Ok([
        support_member(&support.input_manifest, ActionOutputKind::File)?,
        support_member(public, ActionOutputKind::File)?,
        support_member(mapping, ActionOutputKind::File)?,
        support_member(&support.tree, ActionOutputKind::RunfilesTree)?,
    ])
}

/// Refuse invalid shapes before retaining tentative membership edges. Exact
/// owners, producers and path prefixes still belong to selected validation.
pub(in crate::runtime) fn precheck_coupled_support(
    support: &RunfilesSupport,
    charge: impl FnOnce(usize, usize) -> Result<(), GraphReceiptError>,
) -> Result<bool, GraphReceiptError> {
    // Four member inspections and at most the fixed public suffix bytes.
    charge(4 + PUBLIC_MANIFEST_SUFFIX.len(), 0)?;
    let Ok([_, public, _, tree]) = support_members(support) else {
        return Ok(false);
    };
    let path = public.output.path();
    Ok(
        path.len().checked_sub(PUBLIC_MANIFEST_SUFFIX.len()) == Some(tree.output.path().len())
            && path.ends_with(PUBLIC_MANIFEST_SUFFIX),
    )
}

#[derive(Debug)]
pub(in crate::runtime) struct ValidatedSupportProducers<'a> {
    symlink_tree: &'a ConfiguredAction,
    runfiles_tree: &'a ConfiguredAction,
}

impl<'a> ValidatedSupportProducers<'a> {
    pub(in crate::runtime) fn coupled_peer(
        &self,
        action: &ConfiguredAction,
    ) -> Option<&'a ConfiguredAction> {
        if std::ptr::eq(action, self.symlink_tree) {
            Some(self.runfiles_tree)
        } else if std::ptr::eq(action, self.runfiles_tree) {
            Some(self.symlink_tree)
        } else {
            None
        }
    }
}

/// Validate the four producers of a support group without observing any bytes.
pub(in crate::runtime) fn validate_support<'a>(
    action: &ConfiguredAction,
    support: &Arc<RunfilesSupport>,
    mut resolve: impl FnMut(&AnalysisArtifact) -> Result<&'a ConfiguredAction, Arc<str>>,
    same_support: impl Fn(&Arc<RunfilesSupport>, &Arc<RunfilesSupport>) -> bool,
) -> Result<ValidatedSupportProducers<'a>, Arc<str>> {
    let members = support_members(support)?;
    let proven = validate_support_members(
        action,
        support,
        members,
        |_, artifact| resolve(artifact),
        same_support,
        PartialEq::eq,
    )?;
    let [_, public, _, tree] = members;
    if !has_public_manifest_path(public, tree) {
        return Err("runfiles public manifest is outside its support tree".into());
    }
    Ok(proven)
}

fn has_public_manifest_path(public: SupportMember<'_>, tree: SupportMember<'_>) -> bool {
    public.output.path().strip_prefix(tree.output.path()) == Some(PUBLIC_MANIFEST_SUFFIX)
}

fn validate_support_members<'a, E: From<&'static str>>(
    action: &ConfiguredAction,
    support: &Arc<RunfilesSupport>,
    [input, public, mapping, tree]: [SupportMember<'_>; 4],
    mut resolve: impl FnMut(usize, &AnalysisArtifact) -> Result<&'a ConfiguredAction, E>,
    same_support: impl Fn(&Arc<RunfilesSupport>, &Arc<RunfilesSupport>) -> bool,
    same_output: impl Fn(&ActionOutput, &ActionOutput) -> bool,
) -> Result<ValidatedSupportProducers<'a>, E> {
    let owner = action.context().owner();
    let expected_owner = owner.artifact_owner();
    let mut validate = |kind, member: SupportMember<'_>| -> Result<&'a ConfiguredAction, E> {
        let SupportMember {
            artifact,
            owner: actual_owner,
            output,
        } = member;
        if actual_owner != &expected_owner {
            return Err("runfiles support artifact owner or kind differs".into());
        }
        let candidate = resolve(kind, artifact)?;
        if candidate.context().owner() != owner
            || !matches!(candidate.outputs(), [declared] if same_output(declared, output))
        {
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
        if !expected
            || !same_support(spec.support(), support)
            || !same_output(spec.output(), output)
        {
            return Err("runfiles artifacts do not share the exact retained support".into());
        }
        Ok(candidate)
    };
    validate(0, input)?;
    let symlink_tree = validate(1, public)?;
    validate(2, mapping)?;
    let runfiles_tree = validate(3, tree)?;
    Ok(ValidatedSupportProducers {
        symlink_tree,
        runfiles_tree,
    })
}

/// Reuse the selected declaration's owner-local batch when every member
/// matches its retained support and output by exact backing.
pub(in crate::runtime) fn validate_registered_support<'a>(
    action: &ConfiguredAction,
    actions: &'a [ConfiguredAction],
    local: usize,
    mut charge: impl FnMut(usize, usize) -> Result<(), GraphReceiptError>,
) -> Result<Option<ValidatedSupportProducers<'a>>, GraphReceiptError> {
    let (support, offset) = match action.runfiles_support_spec() {
        Some(RunfilesSupportActionSpec::SymlinkTree { support, .. }) => (support, 2),
        Some(RunfilesSupportActionSpec::RunfilesTree { support, .. }) => (support, 3),
        _ => return Ok(None),
    };
    // default_actions registers mapping, input, public, and tree in this
    // order. Locations are only candidates until each binding is checked.
    charge(1, 0)?;
    let Some(batch @ [mapping, input, public, tree]) = local
        .checked_sub(offset)
        .and_then(|start| actions.get(start..))
        .and_then(|tail| tail.first_chunk::<4>())
    else {
        return Ok(None);
    };
    if !std::ptr::eq(action, &batch[offset]) {
        return Ok(None);
    }
    // Four fixed role, owner, output and support binding checks.
    charge(4 * 4, 0)?;
    let Ok(members) = support_members(support) else {
        return Ok(None);
    };
    let by_role = [input, public, mapping, tree];
    let Ok(proven) = validate_support_members::<&'static str>(
        action,
        support,
        members,
        |role, _| Ok(by_role[role]),
        Arc::ptr_eq,
        ActionOutput::shares_backing_with,
    ) else {
        return Ok(None);
    };
    let [_, public, _, tree] = members;
    Ok(registered_manifest_path_matches(public.output, tree.output, charge)?.then_some(proven))
}

fn registered_manifest_path_matches(
    public: &ActionOutput,
    tree: &ActionOutput,
    mut charge: impl FnMut(usize, usize) -> Result<(), GraphReceiptError>,
) -> Result<bool, GraphReceiptError> {
    charge(1, 0)?;
    // The default support artifacts clone one immutable bin root. Comparing
    // only their suffixes is exact when that prefix has the same backing.
    let (public, tree) = if std::ptr::eq(public.root().path(), tree.root().path()) {
        (public.root_relative_path(), tree.root_relative_path())
    } else {
        (public.path(), tree.path())
    };
    charge(tree.len() + PUBLIC_MANIFEST_SUFFIX.len(), 0)?;
    Ok(public.strip_prefix(tree) == Some(PUBLIC_MANIFEST_SUFFIX))
}

#[test]
fn registered_manifest_path_uses_only_a_shared_root_prefix() {
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_configuration_v2::StarlarkOption;
    use slug_configuration_v2::StarlarkOptionScope;
    use slug_identity_v2::CanonicalLabel;

    let root = crate::runtime::configured_output::test_root();
    let tree = ActionOutput::new(
        root.clone(),
        "binary.runfiles",
        ActionOutputKind::RunfilesTree,
    );
    let check = |root: DerivedArtifactRoot, path, quote, matched| {
        let public = ActionOutput::new(root, path, ActionOutputKind::File);
        let run = |mut remaining: usize| {
            registered_manifest_path_matches(&public, &tree, |visits, bytes| {
                assert_eq!(bytes, 0);
                remaining = remaining
                    .checked_sub(visits)
                    .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
                Ok(())
            })
            .map(|result| (result, remaining))
        };
        assert_eq!(run(quote), Ok((matched, 0)));
        assert_eq!(
            run(quote - 1),
            Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
        );
    };
    let shared = 1 + tree.root_relative_path().len() + PUBLIC_MANIFEST_SUFFIX.len();
    let full = 1 + tree.path().len() + PUBLIC_MANIFEST_SUFFIX.len();
    assert!(shared < full);
    check(root.clone(), "binary.runfiles/MANIFEST", shared, true);
    check(root.clone(), "Binary.runfiles/MANIFEST", shared, false);
    check(
        DerivedArtifactRoot::bin(root.configuration().clone()).unwrap(),
        "binary.runfiles/MANIFEST",
        full,
        true,
    );
    let foreign = root
        .configuration()
        .with_starlark_option(StarlarkOption::string(
            CanonicalLabel::parse("@@//:setting").unwrap(),
            "other",
            StarlarkOptionScope::Default,
        ));
    check(
        DerivedArtifactRoot::bin(foreign).unwrap(),
        "binary.runfiles/MANIFEST",
        full,
        false,
    );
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
        return Err(error(
            "FilesToRun support differs from its exact runfiles producer".into(),
        ));
    }
    let executable = provider
        .executable()
        .ok_or_else(|| error("FilesToRun runfiles support has no executable".into()))?;
    if !contains(support, executable)? {
        return Err(error(
            "FilesToRun executable is absent from its runfiles support".into(),
        ));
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

#[derive(Clone, Copy)]
pub(in crate::runtime) enum ProviderDebit {
    Sources,
    Occurrence,
    Membership,
}

/// Admit already-selected Spawn provider bindings inside a bounded proof.
/// The ordinary lane still admits structurally equal independent support.
pub(in crate::runtime) fn validate_providers_charged<'a>(
    spawn: &SpawnSpec,
    resolve: impl Fn(&AnalysisArtifact) -> Result<&'a ConfiguredAction, GraphReceiptError>,
    mut charge: impl FnMut(ProviderDebit, usize, usize) -> Result<(), GraphReceiptError>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] completed: &mut [u32; 2],
) -> Result<(), GraphReceiptError> {
    const SUPPORT: GraphReceiptError =
        GraphReceiptError::Unsupported("FilesToRun prerequisite support");
    let shells = spawn
        .inputs()
        .sources()
        .len()
        .checked_add(spawn.tools().sources().len())
        .and_then(|sources| sources.checked_add(1))
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    charge(ProviderDebit::Sources, shells, 0)?;
    visit_files_to_run(spawn, |provider| {
        charge(ProviderDebit::Occurrence, 1, 0)?;
        validate_provider(
            provider,
            &resolve,
            Arc::ptr_eq,
            |support, executable| {
                let inputs = RetainedArtifactInputs::new(support.runfiles.files.clone())
                    .map_err(|_| SUPPORT)?;
                let debit = |work, bytes| charge(ProviderDebit::Membership, work, bytes);
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let mut singleton = false;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let result = inputs.contains_charged_observing_singleton(
                    executable,
                    debit,
                    || SUPPORT,
                    || singleton = true,
                );
                #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                let result = inputs.contains_charged(executable, debit, || SUPPORT);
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
