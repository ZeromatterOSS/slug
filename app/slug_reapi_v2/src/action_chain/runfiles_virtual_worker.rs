//! Virtual RunfilesTree dependencies and the separate consumer layout.

use std::collections::HashMap;

use slug_build_api_v2::RunfilesLayoutTarget;
use slug_core_v2::runtime::PreparedActionPlan;

use super::native_support_worker::WORKER_PATH;
use super::*;
use crate::action_cache::valid_worker_path;

const WORKER_NAMESPACE: &str = "__slug_native_support__";
pub(super) const RECIPE_PATH: &str = "__slug_native_support__/runfiles_virtual";
pub(super) const RECEIPT_PATH: &str = "__slug_native_support__/runfiles_virtual_result";
const MAGIC: &[u8; 8] = b"SLUGVR\x02\0";
const RECEIPT_MAGIC: &[u8; 8] = b"SLUGVO\x02\0";
const HEADER_BYTES: usize = 20;
const MAX_ROWS: usize = 65_536;
const MAX_RECIPE_BYTES: usize = 8 * 1024 * 1024;
const MAX_RECEIPT_BYTES: usize = 9 * 1024 * 1024;

pub(super) struct VirtualRunfilesTemplate {
    plan: VirtualRunfilesPlan,
    command: ReapiCommand,
    worker: ReapiBlob,
}

impl VirtualRunfilesTemplate {
    pub(super) fn prepare(
        plan: &PreparedActionPlan,
        index: usize,
        output: &ActionOutput,
        sources: &HashMap<AnalysisArtifact, (usize, ReapiDigest)>,
        worker: &ReapiBlob,
        defaults: &BTreeMap<String, String>,
    ) -> Result<Self, RemoteExecutionError> {
        let runfiles = VirtualRunfilesPlan::prepare(plan, index, output, sources)?;
        let command = native_support_worker::command(
            plan.actions()[index].action().context(),
            defaults,
            ["runfiles-metadata".to_owned()],
            RECEIPT_PATH,
        )?;
        Ok(Self {
            plan: runfiles,
            command,
            worker: worker.clone(),
        })
    }

    pub(super) fn bind(
        &self,
        results: &[ActionChainStepResult],
    ) -> Result<LookupAction, RemoteExecutionError> {
        let input = self.plan.bind_inputs(results)?;
        let (recipe, expected) = self.plan.bind_recipe(&input)?;
        let tree = ReapiInputTree::from_worker_recipe_with_entries(
            input.files,
            input.directories,
            RECIPE_PATH,
            &recipe,
            WORKER_PATH,
            &self.worker,
        )
        .map_err(command_error)?;
        Ok(LookupAction::new(
            BoundAction {
                command: self.command.clone(),
                tree,
                sources: input.sources,
                generated: input.generated,
                local: input.local,
            },
            Some(Box::new(NativeSupportCompletion::RunfilesTree {
                output: self.plan.output().clone(),
                expected,
            })),
        ))
    }
}

pub(super) struct VirtualRunfilesPlan {
    output: ActionOutput,
    direct: Vec<Binding>,
    recipe: Vec<u8>,
}

impl VirtualRunfilesPlan {
    pub(super) fn prepare(
        plan: &PreparedActionPlan,
        index: usize,
        exact_output: &ActionOutput,
        sources: &HashMap<AnalysisArtifact, (usize, ReapiDigest)>,
    ) -> Result<Self, RemoteExecutionError> {
        let step = plan
            .actions()
            .get(index)
            .ok_or_else(|| protocol("virtual runfiles action is outside the prepared plan"))?;
        let action = step.action();
        let Some(RunfilesSupportActionSpec::RunfilesTree { support, output }) =
            action.runfiles_support_spec()
        else {
            return Err(protocol(
                "virtual runfiles action has the wrong producer family",
            ));
        };
        if output != exact_output
            || output.kind() != ActionOutputKind::RunfilesTree
            || action.outputs() != [output.clone()]
            || !matches!(&support.tree, AnalysisArtifact::Derived { owner, output: tree_output }
                if owner == &action.context().owner().artifact_owner() && tree_output == output)
        {
            return Err(protocol(
                "virtual runfiles action differs from its retained output",
            ));
        }
        if step.inputs().len() > MAX_ROWS {
            return Err(command_error("virtual runfiles direct input limit"));
        }
        let mut direct_bytes_left = MAX_RECIPE_BYTES - HEADER_BYTES;
        let mut direct = Vec::with_capacity(step.inputs().len());
        for input in step.inputs() {
            if let AnalysisArtifact::Derived { output, .. } = input.artifact()
                && !matches!(
                    output.kind(),
                    ActionOutputKind::File | ActionOutputKind::Directory
                )
            {
                return Err(protocol("unsupported virtual runfiles direct input kind"));
            }
            if input.producer().is_some_and(|producer| producer >= index) {
                return Err(protocol(
                    "virtual runfiles input producer has not been planned earlier",
                ));
            }
            let binding = Binding::prepare(input, sources, plan)?;
            if !valid_worker_path(binding.path()) {
                return Err(command_error("invalid virtual runfiles worker path"));
            }
            direct_bytes_left = direct_bytes_left
                .checked_sub(3 + binding.path().len())
                .ok_or_else(|| command_error("virtual runfiles recipe byte limit"))?;
            direct.push((input.artifact(), binding));
        }
        let layout = support.layout().map_err(command_error)?;
        Self::from_rows(
            output,
            direct,
            layout.entries().iter().map(|entry| {
                let target = match entry.target() {
                    RunfilesLayoutTarget::Empty => None,
                    RunfilesLayoutTarget::Artifact(artifact) => Some(artifact),
                };
                (entry.path(), target)
            }),
        )
    }

    fn from_rows<'a>(
        output: &ActionOutput,
        mut direct: Vec<(&'a AnalysisArtifact, Binding)>,
        logical: impl ExactSizeIterator<Item = (&'a str, Option<&'a AnalysisArtifact>)> + Clone,
    ) -> Result<Self, RemoteExecutionError> {
        if direct.len() > MAX_ROWS || logical.len() > MAX_ROWS {
            return Err(command_error("virtual runfiles recipe row limit"));
        }
        direct.sort_unstable_by(|(_, left), (_, right)| left.path().cmp(right.path()));
        validate_paths(
            direct
                .iter()
                .map(|(_, input)| input.path())
                .chain([WORKER_NAMESPACE]),
        )?;
        validate_paths(logical.clone().map(|(path, _)| path))?;

        let mut recipe = MAGIC.to_vec();
        recipe.extend_from_slice(&(direct.len() as u32).to_le_bytes());
        recipe.extend_from_slice(&(logical.len() as u32).to_le_bytes());
        recipe.extend_from_slice(&0u32.to_le_bytes());
        let mut resolved = HashMap::with_capacity(direct.len());
        for (index, (artifact, input)) in direct.iter().enumerate() {
            let kind = match input {
                Binding::Source { .. } => 0,
                Binding::Generated { output, .. } => match output.kind() {
                    ActionOutputKind::File => 0,
                    ActionOutputKind::Directory => 1,
                    _ => return Err(protocol("unsupported virtual runfiles direct input kind")),
                },
                _ => return Err(protocol("unsupported virtual runfiles direct input")),
            };
            append_path(&mut recipe, input.path(), &[kind])?;
            if resolved.insert(*artifact, index as u32).is_some() {
                return Err(protocol(
                    "virtual runfiles direct input repeats an artifact",
                ));
            }
        }
        let mut previous = None;
        for (path, target) in logical {
            if previous.is_some_and(|previous| previous >= path) {
                return Err(protocol(
                    "virtual runfiles logical paths are not strictly ordered",
                ));
            }
            previous = Some(path);
            let direct_index = match target {
                Some(artifact) => *resolved.get(artifact).ok_or_else(|| {
                    protocol("virtual runfiles logical target has no exact direct input")
                })?,
                None => u32::MAX,
            };
            append_path(&mut recipe, path, &direct_index.to_le_bytes())?;
        }
        Ok(Self {
            output: output.clone(),
            direct: direct.into_iter().map(|(_, input)| input).collect(),
            recipe,
        })
    }

    pub(super) fn output(&self) -> &ActionOutput {
        &self.output
    }

    #[cfg(test)]
    fn recipe(&self) -> &[u8] {
        &self.recipe
    }

    /// Use the actual prepared sources and exact completed producer metadata.
    /// The worker may read these inputs without interpreting the logical links.
    pub(super) fn bind_inputs(
        &self,
        completed: &[ActionChainStepResult],
    ) -> Result<BoundInputs, RemoteExecutionError> {
        let mut bound = BoundInputs::default();
        for input in &self.direct {
            bound.add(input, completed)?;
        }
        Ok(bound)
    }

    /// Add the exact bound REAPI file and directory rows. The expected result
    /// includes filesystem facts that the worker must read independently.
    fn bind_recipe(
        &self,
        input: &BoundInputs,
    ) -> Result<(ReapiBlob, ReapiDigest), RemoteExecutionError> {
        let row_count = input.files.len() + input.directories.len();
        if row_count > MAX_ROWS {
            return Err(command_error("virtual runfiles fact row limit"));
        }
        let mut facts = Vec::with_capacity(row_count);
        facts.extend(input.files.iter().map(|file| (file.path(), Some(file))));
        facts.extend(input.directories.iter().map(|path| (path.as_str(), None)));
        facts.sort_unstable_by_key(|(path, _)| *path);
        if facts.windows(2).any(|rows| rows[0].0 == rows[1].0) {
            return Err(protocol("virtual runfiles fact paths overlap"));
        }
        let mut recipe = self.recipe.clone();
        recipe[16..HEADER_BYTES].copy_from_slice(&(row_count as u32).to_le_bytes());
        let mut receipt = recipe.clone();
        receipt[..RECEIPT_MAGIC.len()].copy_from_slice(RECEIPT_MAGIC);
        for (path, file) in facts {
            if path.split('/').next() == Some(WORKER_NAMESPACE) {
                return Err(protocol(
                    "virtual runfiles fact overlaps the worker namespace",
                ));
            }
            let start = recipe.len();
            append_path(&mut recipe, path, &[u8::from(file.is_none())])?;
            receipt.extend_from_slice(&recipe[start..]);
            if let Some(file) = file {
                receipt.extend_from_slice(&file.digest().size_bytes().to_le_bytes());
                receipt.push(u8::from(file.is_executable()));
            }
            if receipt.len() > MAX_RECEIPT_BYTES {
                return Err(command_error("virtual runfiles receipt byte limit"));
            }
        }
        Ok((
            ReapiBlob::from_bytes(recipe),
            ReapiDigest::of_bytes(&receipt),
        ))
    }
}

// Each row carries a typed prefix, then a u16-length canonical path.
fn append_path(
    recipe: &mut Vec<u8>,
    path: &str,
    prefix: &[u8],
) -> Result<(), RemoteExecutionError> {
    if !valid_worker_path(path) {
        return Err(command_error("invalid virtual runfiles worker path"));
    }
    if prefix.len() + 2 + path.len() > MAX_RECIPE_BYTES - recipe.len() {
        return Err(command_error("virtual runfiles recipe byte limit"));
    }
    recipe.extend_from_slice(prefix);
    recipe.extend_from_slice(&(path.len() as u16).to_le_bytes());
    recipe.extend_from_slice(path.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_identity_v2::CanonicalLabel;

    use super::*;

    fn tree_output() -> ActionOutput {
        ActionOutput::new(
            crate::test_roots::root(),
            "tool.runfiles",
            ActionOutputKind::RunfilesTree,
        )
    }

    #[test]
    fn virtual_runfiles_keeps_unmapped_raw_inputs_and_binds_verified_tree() {
        let source = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:obscured").unwrap());
        let tool = ActionOutput::new(
            crate::test_roots::root(),
            "producer-tree",
            ActionOutputKind::Directory,
        );
        let generated = AnalysisArtifact::Derived {
            owner: AnalysisConfiguredTargetKey::new(
                CanonicalLabel::parse("@@//:producer").unwrap(),
                b"config".as_slice(),
            ),
            output: tool.clone(),
        };
        let raw = source.path().into_owned();
        let remote = generated.path().into_owned();
        let source_digest = ReapiDigest::of_bytes(b"a distinct unmapped source");
        let generated_digest = ReapiDigest::of_bytes(b"verified tree file");
        let output = tree_output();
        let plan = VirtualRunfilesPlan::from_rows(
            &output,
            vec![
                (
                    &source,
                    Binding::Source {
                        path: raw.clone(),
                        digest: source_digest.clone(),
                        index: 4,
                    },
                ),
                (
                    &generated,
                    Binding::Generated {
                        path: remote.clone(),
                        producer: 0,
                        output: tool,
                    },
                ),
            ],
            [("logical/alias", Some(&generated)), ("logical/empty", None)].into_iter(),
        )
        .unwrap();
        assert_eq!(plan.output(), &output);
        assert_eq!(
            &plan.recipe()[..HEADER_BYTES],
            b"SLUGVR\x02\0\x02\0\0\0\x02\0\0\0\0\0\0\0"
        );
        let mut rows = &plan.recipe()[HEADER_BYTES..];
        let mut path = |prefix: &[u8], expected: &str| {
            assert!(rows.starts_with(prefix));
            rows = &rows[prefix.len()..];
            let len = u16::from_le_bytes(rows[..2].try_into().unwrap()) as usize;
            assert_eq!(&rows[2..2 + len], expected.as_bytes());
            rows = &rows[2 + len..];
        };
        path(&[1], &remote);
        path(&[0], &raw);
        path(&0u32.to_le_bytes(), "logical/alias");
        path(&u32::MAX.to_le_bytes(), "logical/empty");
        assert!(rows.is_empty());

        assert!(plan.bind_inputs(&[]).is_err());
        let completed = ActionChainStepResult::Remote(RemoteExecutionResult {
            action_digest: ReapiDigest::of_bytes(b"action"),
            platform_properties: Default::default(),
            result: ActionResult::new(Vec::new()).with_output_directories(vec![
                GeneratedDirectory {
                    path: remote.clone(),
                    tree_digest: ReapiDigest::of_bytes(b"verified tree"),
                    root_digest: ReapiDigest::of_bytes(b"verified root"),
                    directories: vec![String::new(), "empty".into()],
                    files: vec![GeneratedOutput::new(
                        "child",
                        generated_digest.clone(),
                        false,
                    )],
                },
            ]),
            output_blobs: Default::default(),
            evidence: ExecutionEvidence::reapi("synthetic verified producer metadata"),
        });
        let mut bound = plan.bind_inputs(&[completed]).unwrap();
        assert_eq!(bound.sources, BTreeMap::from([(source_digest, 4)]));
        assert_eq!(bound.generated, BTreeSet::from([generated_digest]));
        assert_eq!(bound.directories, [remote.clone()]);
        assert_eq!(bound.files.len(), 2);
        assert!(
            bound
                .files
                .iter()
                .any(|file| file.path() == format!("{remote}/child"))
        );
        assert!(bound.files.iter().all(ReapiInputTreeEntry::is_executable));
        let (_, with_executable) = plan.bind_recipe(&bound).unwrap();
        bound.files[0] = bound.files[0].clone().with_executable(false);
        let (recipe, without_executable) = plan.bind_recipe(&bound).unwrap();
        let tree = ReapiInputTree::from_worker_recipe_with_entries(
            bound.files.clone(),
            bound.directories.clone(),
            RECIPE_PATH,
            &recipe,
            WORKER_PATH,
            &ReapiBlob::from_bytes(b"worker".to_vec()),
        )
        .unwrap();
        let file = &bound.files[0];
        bound.files[0] = ReapiInputTreeEntry::new(
            file.path(),
            ReapiDigest::of_bytes(&vec![b'x'; file.digest().size_bytes() as usize]),
            InputTreeEntryKind::Source,
        )
        .with_executable(false);
        let changed_tree = ReapiInputTree::from_worker_recipe_with_entries(
            bound.files.clone(),
            bound.directories.clone(),
            RECIPE_PATH,
            &recipe,
            WORKER_PATH,
            &ReapiBlob::from_bytes(b"worker".to_vec()),
        )
        .unwrap();
        assert_ne!(with_executable, without_executable);
        assert_eq!(plan.bind_recipe(&bound).unwrap().1, without_executable);
        assert_ne!(tree.root_digest(), changed_tree.root_digest());
    }

    #[test]
    fn virtual_runfiles_rejects_foreign_targets_conflicts_and_recipe_overflow() {
        let foreign = AnalysisArtifact::Source(CanonicalLabel::parse("@@//:foreign").unwrap());
        let output = tree_output();
        let reserved = "__slug_native_support__/workspace_member";
        let direct = Binding::Source {
            path: reserved.to_owned(),
            digest: ReapiDigest::of_bytes(b"workspace data"),
            index: 0,
        };
        assert!(
            VirtualRunfilesPlan::from_rows(&output, vec![(&foreign, direct)], [].into_iter())
                .is_err()
        );
        assert!(
            VirtualRunfilesPlan::from_rows(&output, Vec::new(), [(reserved, None)].into_iter())
                .is_ok()
        );
        for rows in [
            vec![("logical/path", Some(&foreign))],
            vec![("logical", None), ("logical/child", None)],
            vec![("logical/../parent", None)],
        ] {
            assert!(VirtualRunfilesPlan::from_rows(&output, Vec::new(), rows.into_iter()).is_err());
        }
        assert!(append_path(&mut Vec::new(), &"x".repeat(256), &[0]).is_err());
        let mut full = vec![0; MAX_RECIPE_BYTES - 4];
        append_path(&mut full, "a", &[0]).unwrap();
        let length = full.len();
        assert!(append_path(&mut full, "a", &[0]).is_err());
        assert_eq!(full.len(), length);
    }
}
