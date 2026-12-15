//! Dependency planning over a validated configured closure. No execution.

use std::sync::Arc;

use allocative::Allocative;
use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutputMetadata;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::RunfilesSupportActionSpec;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use super::configured_action_closure::ValidatedActionClosure;
use super::configured_action_closure::scalar_file_write;
use super::dice::source_staging::declared_artifacts;
use super::symlink_action_equivalence::admitted_artifact_symlink;

pub(in crate::runtime) mod runfiles;
pub(in crate::runtime) mod symlink;

type Coordinate = (usize, usize);

#[cfg(all(
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
const BOOTSTRAP_ACTION_LIMIT: usize = 4_096;

#[cfg(all(
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub(super) enum BootstrapProducerSelection {
    Fingerprint([u8; 32]),
    ExecRustc {
        owner: CanonicalLabel,
        ordinal: usize,
        output: Arc<str>,
    },
}

#[cfg(all(
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl BootstrapProducerSelection {
    pub(super) fn resolve(
        &self,
        actions: &[PlannedAction],
    ) -> Result<(ConfiguredTargetKey, usize, [u8; 32], bool), Arc<str>> {
        let expected = match self {
            Self::Fingerprint(expected) => *expected,
            Self::ExecRustc {
                owner,
                ordinal,
                output,
            } => {
                if !(1..=BOOTSTRAP_ACTION_LIMIT).contains(&actions.len()) {
                    return Err("bootstrap producer plan is outside the action bound".into());
                }
                let mut candidates = actions.iter().filter(|step| {
                    let action = step.action();
                    let configured = action.context().owner();
                    step.ordinal == *ordinal
                        && configured.label().bazel_natural_cmp(owner).is_eq()
                        && configured.configuration().kind()
                            == slug_analysis_v2::ConfigurationKind::Exec
                        && action.spawn_spec().is_some()
                        && action.mnemonic() == "Rustc"
                        && action.outputs().iter().any(|candidate| {
                            candidate.kind() == ActionOutputKind::File
                                && candidate.metadata() == ActionOutputMetadata::Ordinary
                                && candidate.root_relative_path() == output.as_ref()
                        })
                });
                let step = candidates
                    .next()
                    .ok_or("bootstrap exec Rustc declaration is absent")?;
                if candidates.next().is_some() {
                    return Err("bootstrap exec Rustc declaration is ambiguous".into());
                }
                step.bootstrap_producer_sha256()?
            }
        };
        let (owner, ordinal, legacy_format) =
            PlannedAction::find_bootstrap_producer(actions, expected)?;
        Ok((owner, ordinal, expected, legacy_format))
    }
}

/// A declared input and, for generated inputs, its producer in `actions()`.
/// Artifact leaves are projection-owned; their retained depset graphs are not copied.
#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct PlannedActionInput {
    artifact: AnalysisArtifact,
    producer: Option<usize>,
}
impl PlannedActionInput {
    pub fn artifact(&self) -> &AnalysisArtifact {
        &self.artifact
    }
    pub fn producer(&self) -> Option<usize> {
        self.producer
    }
}

#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct PlannedAction {
    owner: Arc<ConfiguredNodeResult>,
    ordinal: usize,
    inputs: Vec<PlannedActionInput>,
}
impl PlannedAction {
    pub fn action(&self) -> &ConfiguredAction {
        &self.owner.actions()[self.ordinal]
    }

    #[cfg(feature = "installed-cquery-diagnostic")]
    #[doc(hidden)]
    pub fn bootstrap_owner_ordinal(&self) -> usize {
        self.ordinal
    }

    pub fn inputs(&self) -> &[PlannedActionInput] {
        &self.inputs
    }

    #[cfg(all(
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn find_bootstrap_producer(
        actions: &[Self],
        expected: [u8; 32],
    ) -> Result<(ConfiguredTargetKey, usize, bool), Arc<str>> {
        if !(1..=BOOTSTRAP_ACTION_LIMIT).contains(&actions.len()) {
            return Err("bootstrap producer plan is outside the action bound".into());
        }
        // Only the protected diagnostic accepts historical producer witnesses.
        // A current format ambiguity must fail before any legacy comparison.
        for legacy_format in [false, true] {
            let mut selected = None;
            for step in actions {
                if step.bootstrap_producer_sha256_for_diagnostic(legacy_format)? == expected
                    && selected.replace(step).is_some()
                {
                    return Err("bootstrap producer fingerprint is ambiguous".into());
                }
            }
            if let Some(step) = selected {
                return Ok((step.action().context().owner().clone(), step.ordinal, legacy_format));
            }
        }
        Err("bootstrap producer fingerprint is absent".into())
    }

    /// Bootstrap receipt association with this exact chosen declaration.
    /// Independent of the plan position and the REAPI action contents.
    pub fn bootstrap_producer_sha256(&self) -> Result<[u8; 32], &'static str> {
        let owner = self
            .owner
            .configured_target_key()
            .ok_or("bootstrap producer has no configured owner")?;
        Self::bootstrap_producer_digest(owner, self.ordinal, self.action(), 512 * 1024)
            .map(|(digest, _)| digest)
    }

    /// Select the preimage used in the protected historical producer diagnostic.
    #[doc(hidden)]
    #[cfg(all(
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn bootstrap_producer_sha256_for_diagnostic(
        &self,
        legacy_format: bool,
    ) -> Result<[u8; 32], &'static str> {
        let owner = self
            .owner
            .configured_target_key()
            .ok_or("bootstrap producer has no configured owner")?;
        Self::encode_bootstrap_producer(owner, self.ordinal, self.action(), 512 * 1024, legacy_format)
            .map(|(digest, _)| digest)
    }

    /// The existing Build producer framing, also used from independently selected roots.
    pub(super) fn bootstrap_producer_digest(
        owner: &ConfiguredTargetKey,
        ordinal: usize,
        action: &ConfiguredAction,
        limit: usize,
    ) -> Result<([u8; 32], usize), &'static str> {
        Self::encode_bootstrap_producer(owner, ordinal, action, limit, false)
    }

    fn encode_bootstrap_producer(
        owner: &ConfiguredTargetKey,
        ordinal: usize,
        action: &ConfiguredAction,
        limit: usize,
        legacy_format: bool,
    ) -> Result<([u8; 32], usize), &'static str> {
        // Borrow the same native identity fields as ConfiguredTargetKey::artifact_owner.
        let configuration = owner
            .configuration()
            .slug_configuration()
            .ok_or("bootstrap producer requires a native configuration")?;
        let kind = match action.kind() {
            ActionKind::Spawn => 1,
            ActionKind::Write { .. } => 2,
            ActionKind::ArtifactSymlink => 3,
            ActionKind::RepoMappingManifest => 4,
            ActionKind::SourceSymlinkManifest => 5,
            ActionKind::SymlinkTree => 6,
            ActionKind::RunfilesTree => 7,
            ActionKind::AbsoluteSymlink => 8,
            ActionKind::SolibSymlink => 9,
            ActionKind::CppCompile => 10,
            ActionKind::BuildInfoTransform => 11,
            ActionKind::ArgsWrite => 12,
            ActionKind::WriteJson { .. } => 13,
            ActionKind::ExpandTemplate { .. } => 14,
            ActionKind::Run => 15,
            ActionKind::RunShell { .. } => 16,
            ActionKind::Symlink { .. } => 17,
        };
        let limit = limit.min(512 * 1024);
        let mut encoder = BootstrapProducerEncoder {
            hash: Sha256::new(),
            remaining: limit,
        };
        encoder.fixed(if legacy_format {
            b"slug.bootstrap-producer\0\x01"
        } else {
            b"slug.bootstrap-producer\0\x02"
        })?;
        encoder.label(owner.label())?;
        if legacy_format {
            encoder.bytes(configuration.canonical_bytes())?;
        } else {
            // The native configuration already commits its complete canonical
            // payload under its versioned projection domain when it is formed.
            encoder.fixed(configuration.projection().as_bytes())?;
        }
        if let Some(platform) = owner.toolchain_execution_platform() {
            encoder.fixed(&[1])?;
            encoder.label(platform)?;
        } else {
            encoder.fixed(&[0])?;
        }
        encoder.count(ordinal)?;
        encoder.fixed(&[kind])?;
        encoder.bytes(action.mnemonic().as_bytes())?;
        encoder.count(action.outputs().len())?;
        for output in action.outputs() {
            let kind = match output.kind() {
                ActionOutputKind::File => 1,
                ActionOutputKind::Directory => 2,
                ActionOutputKind::Symlink => 3,
                ActionOutputKind::RunfilesTree => 4,
            };
            let metadata = match output.metadata() {
                ActionOutputMetadata::Ordinary => 1,
                ActionOutputMetadata::Constant => 2,
            };
            // The validated closure requires this root's complete configuration
            // to equal the owner configuration already encoded above.
            encoder.bytes(output.root().path().as_bytes())?;
            encoder.bytes(output.root_relative_path().as_bytes())?;
            encoder.fixed(&[kind, metadata])?;
        }
        Ok((encoder.hash.finalize().into(), limit - encoder.remaining))
    }
}

struct BootstrapProducerEncoder {
    hash: Sha256,
    remaining: usize,
}

impl BootstrapProducerEncoder {
    fn fixed(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or("bootstrap producer encoding exceeds 512 KiB")?;
        self.hash.update(bytes);
        Ok(())
    }

    fn count(&mut self, value: usize) -> Result<(), &'static str> {
        self.fixed(&(value as u64).to_be_bytes())
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.count(bytes.len())?;
        self.fixed(bytes)
    }

    fn label(&mut self, label: &CanonicalLabel) -> Result<(), &'static str> {
        self.bytes(label.package().repo().as_str().as_bytes())?;
        self.bytes(label.package().package().as_str().as_bytes())?;
        self.bytes(label.target().as_str().as_bytes())?;
        if let Some(mapping) = label.mapping_id() {
            self.fixed(&[1])?;
            self.bytes(mapping.as_str().as_bytes())
        } else {
            self.fixed(&[0])
        }
    }
}

/// Prerequisite-first declared action plan. The selected execution representative
/// is last. This metadata retains its action owners and carries no execution authority.
#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct ActionPrerequisitePlan {
    actions: Vec<PlannedAction>,
}
impl ActionPrerequisitePlan {
    pub fn actions(&self) -> &[PlannedAction] {
        &self.actions
    }

    pub(super) fn new(
        closure: &ValidatedActionClosure,
        selected_owner: &ConfiguredTargetKey,
        selected_action: usize,
    ) -> Result<Self, Arc<str>> {
        let owners = closure.owners();
        let selected = owners
            .iter()
            .position(|owner| owner.configured_target_key() == Some(selected_owner))
            .ok_or("selected action owner is absent from validated closure")?;
        let action = owners[selected]
            .actions()
            .get(selected_action)
            .ok_or("selected action ordinal is absent from validated closure")?;
        if action.runfiles_support_spec().is_some() {
            return Err("runfiles support requires requested-artifact execution".into());
        }
        let forest = plan_roots(closure, PlanRoots::Action((selected, selected_action)))?;
        if forest.producers[0] != forest.actions.len().checked_sub(1) {
            return Err("coupled runfiles completion requires requested-artifact execution".into());
        }
        Ok(Self {
            actions: forest.actions,
        })
    }
}

/// One prerequisite forest for the complete ordinary requested artifact set.
/// This immutable plan carries no source-read, execution or publication authority.
#[derive(Debug, Eq, PartialEq, Allocative)]
pub struct RequestedActionPrerequisitePlan {
    selection: super::RequestedArtifacts,
    actions: Vec<PlannedAction>,
    artifact_producers: Vec<Option<usize>>,
}

impl RequestedActionPrerequisitePlan {
    pub fn selection(&self) -> &super::RequestedArtifacts {
        &self.selection
    }

    /// Prerequisites precede consumers; shared producers appear only once.
    pub fn actions(&self) -> &[PlannedAction] {
        &self.actions
    }

    /// One binding per selection().artifacts() entry. Sources have no producer;
    /// every derived artifact names its producer's index in actions().
    pub fn artifact_producers(&self) -> &[Option<usize>] {
        &self.artifact_producers
    }

    pub(super) fn new(
        closure: &ValidatedActionClosure,
        selection: super::RequestedArtifacts,
    ) -> Result<Self, Arc<str>> {
        let forest = plan_roots(closure, PlanRoots::Artifacts(selection.artifacts()))?;
        Ok(Self {
            selection,
            actions: forest.actions,
            artifact_producers: forest.producers,
        })
    }
}

enum PlanRoots<'a> {
    Action(Coordinate),
    Artifacts(&'a [AnalysisArtifact]),
}

#[derive(Debug)]
struct PlannedForest {
    actions: Vec<PlannedAction>,
    producers: Vec<Option<usize>>,
}

pub(super) fn execution_prerequisite_coordinate(
    closure: &ValidatedActionClosure,
    coordinate: Coordinate,
) -> Result<Coordinate, Arc<str>> {
    let (owner, action) = coordinate;
    let representative = closure.execution_coordinate(owner, action);
    if representative == coordinate {
        return Ok(coordinate);
    }
    let owners = closure.owners();
    let value = &owners[owner].actions()[action];
    if !scalar_file_write(value) && admitted_artifact_symlink(value).is_none() {
        return Err("unsupported shared action prerequisite".into());
    }
    let (representative_owner, representative_action) = representative;
    let retained = &owners[representative_owner].actions()[representative_action];
    let owner_identity = |index: usize| {
        owners[index]
            .configured_target_key()
            .unwrap()
            .artifact_owner()
    };
    if owner_identity(representative_owner).configuration() != owner_identity(owner).configuration()
        || retained.outputs() != value.outputs()
    {
        return Err("shared action representative is absent".into());
    }
    Ok(representative)
}

fn plan_roots(
    closure: &ValidatedActionClosure,
    roots: PlanRoots<'_>,
) -> Result<PlannedForest, Arc<str>> {
    let owners = closure.owners();
    // One owner projection per node, using Analysis's artifact producer.
    let artifact_owners = owners
        .iter()
        .map(|owner| owner.configured_target_key().unwrap().artifact_owner())
        .collect::<Vec<_>>();
    let mut owner_index = SmallMap::new();
    let mut declared: SmallMap<_, Coordinate> = SmallMap::new();
    for (owner, node) in owners.iter().enumerate() {
        if owner_index.insert(&artifact_owners[owner], owner).is_some() {
            return Err("ambiguous retained artifact owner in validated closure".into());
        }
        for (action, value) in node.actions().iter().enumerate() {
            for output in value.outputs() {
                let declared_key = (&artifact_owners[owner], output);
                if let Some(&(previous_owner, previous_action)) = declared.get(&declared_key) {
                    // Keep the first exact declaration. The closure has already
                    // proved this later singleton alias an execution duplicate.
                    if admitted_artifact_symlink(value).is_none()
                        || admitted_artifact_symlink(
                            &owners[previous_owner].actions()[previous_action],
                        )
                        .is_none()
                        || closure.execution_representative(owner, action)
                    {
                        return Err("ambiguous generated output producer".into());
                    }
                } else {
                    declared.insert(declared_key, (owner, action));
                }
            }
        }
    }
    // Canonicalize only coordinates already admitted as shared by the
    // closure. Exact declared owner/output lookup always precedes this.
    let canonical = |coordinate| execution_prerequisite_coordinate(closure, coordinate);
    let producer = |artifact: &AnalysisArtifact| -> Result<Option<Coordinate>, Arc<str>> {
        let (owner, output) = match artifact {
            AnalysisArtifact::Source(_) => return Ok(None),
            AnalysisArtifact::WorkspaceStatus(_) => {
                return Err("workspace-status execution is unsupported".into());
            }
            AnalysisArtifact::Derived { owner, output } => (owner, output),
        };
        if !matches!(
            output.kind(),
            ActionOutputKind::File | ActionOutputKind::Directory | ActionOutputKind::RunfilesTree
        ) {
            return Err("unsupported generated prerequisite artifact kind".into());
        }
        let coordinate = declared.get(&(owner, output)).copied().ok_or_else(|| {
            Arc::<str>::from(format!(
                "missing generated producer for {}:{} ({:?})",
                owner.label(),
                output.path(),
                output.kind()
            ))
        })?;
        if output.kind() == ActionOutputKind::RunfilesTree {
            runfiles::require_tree_producer(
                artifact,
                &owners[coordinate.0].actions()[coordinate.1],
            )?;
        }
        canonical(coordinate).map(Some)
    };
    let complete_trees = match &roots {
        PlanRoots::Artifacts(_) => true,
        PlanRoots::Action((owner, action)) => {
            owners[*owner].actions()[*action].symlink_spec().is_some()
        }
    };
    let seeds = match roots {
        PlanRoots::Action(coordinate) => vec![Some(canonical(coordinate)?)],
        PlanRoots::Artifacts(artifacts) => {
            artifacts.iter().map(&producer).collect::<Result<_, _>>()?
        }
    };
    walk_prerequisites(closure, seeds, producer, complete_trees)
}

fn walk_prerequisites(
    closure: &ValidatedActionClosure,
    seeds: Vec<Option<Coordinate>>,
    producer: impl Fn(&AnalysisArtifact) -> Result<Option<Coordinate>, Arc<str>>,
    complete_trees: bool,
) -> Result<PlannedForest, Arc<str>> {
    type Inputs = Vec<(AnalysisArtifact, Option<Coordinate>)>;
    enum Visit {
        Enter(Coordinate),
        Exit(Coordinate, Inputs),
    }
    let owners = closure.owners();
    let mut pending = seeds
        .iter()
        .rev()
        .filter_map(|seed| seed.map(Visit::Enter))
        .collect::<Vec<_>>();
    // None means on the current DFS path; Some is the emitted plan index.
    let mut states: SmallMap<Coordinate, Option<usize>> = SmallMap::new();
    let mut actions = Vec::new();
    let mut deferred = Vec::new();
    let mut coupled = SmallSet::new();
    while let Some(visit) = pending.pop().or_else(|| deferred.pop().map(Visit::Enter)) {
        match visit {
            Visit::Enter(coordinate) => {
                match states.get(&coordinate) {
                    Some(Some(_)) => continue,
                    Some(None) => return Err("cycle in generated action prerequisites".into()),
                    None => {}
                }
                states.insert(coordinate, None);
                let action = &owners[coordinate.0].actions()[coordinate.1];
                if action.kind() == &slug_build_api_v2::ActionKind::BuildInfoTransform {
                    return Err("BuildInfoTransform execution is not admitted".into());
                }
                if action.outputs().iter().any(|output| {
                    output.metadata() == slug_build_api_v2::ActionOutputMetadata::Constant
                }) {
                    return Err("constant-metadata output execution is not admitted".into());
                }
                // A reachable public MANIFEST also completes its physical tree. This
                // is a deferred root, never an input edge (the tree needs MANIFEST).
                if complete_trees
                    && let Some(RunfilesSupportActionSpec::SymlinkTree { support, .. }) =
                        action.runfiles_support_spec()
                {
                    let tree = producer(&support.tree)?
                        .ok_or("runfiles completion tree has no producer")?;
                    if coupled.insert(tree) {
                        deferred.push(tree);
                    }
                }
                if action.outputs().iter().any(|output| {
                    !matches!(
                        output.kind(),
                        ActionOutputKind::File | ActionOutputKind::Directory
                    ) && !(output.kind() == ActionOutputKind::RunfilesTree
                        && matches!(
                            action.runfiles_support_spec(),
                            Some(RunfilesSupportActionSpec::RunfilesTree { .. })
                        ))
                }) {
                    return Err("unsupported generated prerequisite output kind".into());
                }
                let artifacts = if let Some(spawn) = action.spawn_spec() {
                    let artifacts = declared_artifacts(spawn)?;
                    runfiles::validate_providers(spawn, |artifact| {
                        let coordinate = producer(artifact)?.ok_or_else(|| {
                            Arc::from("FilesToRun tree has no generated producer")
                        })?;
                        Ok(&owners[coordinate.0].actions()[coordinate.1])
                    })?;
                    artifacts
                } else if let Some(spec) = action.runfiles_support_spec() {
                    let mut artifacts = SmallSet::new();
                    spec.visit_declared_inputs(|artifact| {
                        artifacts.insert(artifact.clone());
                    });
                    artifacts
                } else if let Some(spec) = action.symlink_spec() {
                    SmallSet::from_iter([symlink::target(action, spec)?.clone()])
                } else if action.cpp_compile_spec().is_some() {
                    return Err("CppCompile discovery-aware prerequisites are not admitted".into());
                } else if scalar_file_write(action) {
                    Default::default()
                } else {
                    return Err("unsupported action family in generated prerequisites".into());
                };
                let mut inputs = Vec::with_capacity(artifacts.len());
                for artifact in artifacts {
                    let input_producer = producer(&artifact)?;
                    inputs.push((artifact, input_producer));
                }
                let prerequisites = inputs
                    .iter()
                    .filter_map(|(_, producer)| *producer)
                    .collect::<Vec<_>>();
                pending.push(Visit::Exit(coordinate, inputs));
                pending.extend(prerequisites.into_iter().rev().map(Visit::Enter));
            }
            Visit::Exit(coordinate, inputs) => {
                let inputs = inputs
                    .into_iter()
                    .map(|(artifact, producer)| PlannedActionInput {
                        artifact,
                        producer: producer.map(|key| {
                            states
                                .get(&key)
                                .copied()
                                .flatten()
                                .expect("prerequisite emitted before consumer")
                        }),
                    })
                    .collect();
                states.insert(coordinate, Some(actions.len()));
                actions.push(PlannedAction {
                    owner: owners[coordinate.0].clone(),
                    ordinal: coordinate.1,
                    inputs,
                });
            }
        }
    }
    let producers = seeds
        .into_iter()
        .map(|seed| {
            seed.map(|key| {
                states
                    .get(&key)
                    .copied()
                    .flatten()
                    .expect("selected producer emitted")
            })
        })
        .collect();
    Ok(PlannedForest { actions, producers })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn bootstrap_producer_digest_binds_the_exact_declared_coordinate() {
    use slug_analysis_v2::ConfigurationKey;
    use slug_analysis_v2::ConfiguredActionOwnerContext;
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionSpec;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_build_api_v2::ProviderCollection;
    use slug_build_api_v2::RunfilesPackageDepset;
    use slug_configuration_v2::StarlarkOption;
    use slug_configuration_v2::StarlarkOptionScope;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let root = crate::runtime::configured_output::test_root();
    let configuration = ConfigurationKey::from_slug(root.configuration().clone());
    let label = CanonicalLabel::parse("@@//pkg:owner").unwrap();
    let owner = ConfiguredTargetKey::new(label, configuration.clone());
    let plan = |owner: ConfiguredTargetKey, ordinal: usize, path: &str| {
        let root =
            DerivedArtifactRoot::bin(owner.configuration().slug_configuration().unwrap().clone())
                .unwrap();
        let write = |path: &str| {
            ActionSpec::new(
                ActionKind::Write {
                    content: String::new(),
                    is_executable: false,
                },
                "FileWrite",
                vec![ActionOutput::new(
                    root.clone(),
                    path,
                    ActionOutputKind::File,
                )],
            )
        };
        let mut actions = Vec::new();
        if ordinal == 1 {
            actions.push(write("other"));
        }
        actions.push(write(path));
        let context =
            Arc::new(ConfiguredActionOwnerContext::unresolved_default(owner.clone()).unwrap());
        let node = ConfiguredNodeResult::new_rule(
            owner.clone(),
            ProviderCollection::from_values(Vec::new(), false).unwrap(),
            None,
            RunfilesPackageDepset::empty(),
        )
        .with_action_specs(actions, vec![context])
        .unwrap();
        let closure = ValidatedActionClosure::new(Arc::from([Arc::new(node)])).unwrap();
        let plan = ActionPrerequisitePlan::new(&closure, &owner, ordinal).unwrap();
        assert_eq!(plan.actions().len(), 1);
        plan
    };
    let digest = |owner: ConfiguredTargetKey, ordinal, path: &str| {
        plan(owner, ordinal, path).actions()[0]
            .bootstrap_producer_sha256()
            .unwrap()
    };
    let baseline = digest(owner.clone(), 0, "out");
    #[cfg(all(
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    {
        let mut actions = plan(owner.clone(), 0, "out").actions;
        actions.insert(0, plan(owner.clone(), 1, "different").actions.remove(0));
        assert_eq!(
            PlannedAction::find_bootstrap_producer(&actions, baseline).unwrap(),
            (owner.clone(), 0, false)
        );
        let legacy = actions[1].bootstrap_producer_sha256_for_diagnostic(true).unwrap();
        assert_ne!(legacy, baseline);
        assert_eq!(
            PlannedAction::find_bootstrap_producer(&actions, legacy).unwrap(),
            (owner.clone(), 0, true),
        );
        assert_eq!(
            PlannedAction::find_bootstrap_producer(&actions[..1], baseline)
                .unwrap_err()
                .as_ref(),
            "bootstrap producer fingerprint is absent",
        );
        actions.push(plan(owner.clone(), 0, "out").actions.remove(0));
        assert_eq!(
            PlannedAction::find_bootstrap_producer(&actions, baseline)
                .unwrap_err()
                .as_ref(),
            "bootstrap producer fingerprint is ambiguous",
        );
    }
    let changed = root
        .configuration()
        .with_starlark_option(StarlarkOption::string(
            CanonicalLabel::parse("@@//:setting").unwrap(),
            "changed",
            StarlarkOptionScope::Default,
        ));
    assert_ne!(changed.canonical_bytes(), root.configuration().canonical_bytes());
    let changed_owner =
        ConfiguredTargetKey::new(owner.label().clone(), ConfigurationKey::from_slug(changed));
    assert_ne!(digest(changed_owner, 0, "out"), baseline);
    assert_eq!(digest(owner.clone(), 0, "out"), baseline);

    let one = plan(owner.clone(), 0, "out");
    let action = one.actions()[0].action();
    // Eight length/count cells, five tag bytes, and the full fixed projection.
    let exact_bytes = b"slug.bootstrap-producer\0\x02".len()
        + 8 * 8
        + 5
        + 32
        + "pkg".len()
        + "owner".len()
        + "FileWrite".len()
        + root.path().len()
        + "out".len();
    assert_eq!(
        PlannedAction::bootstrap_producer_digest(&owner, 0, action, exact_bytes),
        Ok((baseline, exact_bytes)),
    );
    assert_eq!(
        PlannedAction::bootstrap_producer_digest(&owner, 0, action, exact_bytes - 1),
        Err("bootstrap producer encoding exceeds 512 KiB"),
    );

    assert_ne!(digest(owner.clone(), 1, "out"), baseline);
    assert_ne!(digest(owner.clone(), 0, "renamed"), baseline);

    let mapping = RepositoryMapping::new(RepositoryMappingId::new("producer-map").unwrap());
    let mapped = ApparentLabel::parse("//pkg:owner")
        .unwrap()
        .resolve(&mapping);
    assert_eq!(mapped.mapping_id(), Some(mapping.id()));
    let mapped = ConfiguredTargetKey::new(mapped, configuration);
    assert_ne!(digest(mapped, 0, "out"), baseline);
    let toolchain = owner.with_toolchain_execution_platform(Arc::new(
        CanonicalLabel::parse("@@//pkg:platform").unwrap(),
    ));
    assert_ne!(digest(toolchain, 0, "out"), baseline);

    let mut encoder = BootstrapProducerEncoder {
        hash: Sha256::new(),
        remaining: 8,
    };
    assert_eq!(
        encoder.bytes(b"x"),
        Err("bootstrap producer encoding exceeds 512 KiB"),
    );
}
