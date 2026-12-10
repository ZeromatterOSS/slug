//! Worker projection of the physical SymlinkTree, including its manifest link.

use slug_core_v2::runtime::RunfilesTreeNode;

use super::native_support_worker::WORKER_PATH;
use super::*;
use crate::action_cache::valid_worker_path;
use crate::output_tree::native_runfiles::ExpectedRunfilesNode;
use crate::output_tree::native_runfiles::RunfilesSymlinkExpectation;
use crate::output_tree::native_runfiles::validate_worker_target;

const RECIPE_PATH: &str = "__slug_native_support__/symlink_tree";
const MAGIC: &[u8; 8] = b"SLUGST\x01\0";
const MAX_ROWS: u32 = 65_536;
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct RunfilesSymlinkTreeTemplate {
    command: ReapiCommand,
    tool: ReapiBlob,
    recipe: ReapiBlob,
    manifest_input: Binding,
    manifest: LocalManifestResult,
    expected: Arc<RunfilesSymlinkExpectation>,
}

impl RunfilesSymlinkTreeTemplate {
    pub(super) fn prepare(
        inputs: &PreparedActionChainInputs,
        index: usize,
        manifest: LocalManifestResult,
        manifest_input: Binding,
        tool: &ReapiBlob,
        defaults: &BTreeMap<String, String>,
    ) -> Result<Self, RemoteExecutionError> {
        let plan = inputs.plan().map_err(command_error)?;
        let action = plan.actions()[index].action();
        let root = manifest
            .output()
            .path()
            .strip_suffix("/MANIFEST")
            .filter(|path| valid_worker_path(path))
            .ok_or_else(|| protocol("invalid native symlink tree root"))?;
        let input_path = manifest_input.path();
        if !valid_worker_path(input_path) {
            return Err(protocol("invalid native symlink tree input manifest path"));
        }
        validate_paths([WORKER_PATH, RECIPE_PATH, root, input_path].into_iter())?;
        let mut recipe = TreeRecipe::new(root);
        let (tree, source_manifest) = inputs
            .visit_symlink_tree_nodes(index, |path, node| recipe.append(path, node))
            .map_err(command_error)?;
        if tree.path() != root || source_manifest.path() != input_path {
            return Err(protocol(
                "native symlink tree differs from its exact support",
            ));
        }
        let (recipe, expected) = recipe.finish()?;
        let command = native_support_worker::directory_command(
            action.context(),
            defaults,
            [
                "symlink-tree".to_owned(),
                root.to_owned(),
                input_path.to_owned(),
            ],
            root,
        )?;
        Ok(Self {
            command,
            tool: tool.clone(),
            recipe,
            manifest_input,
            manifest,
            expected: Arc::new(expected),
        })
    }

    pub(super) fn bind(
        &self,
        results: &[ActionChainStepResult],
    ) -> Result<LookupAction, RemoteExecutionError> {
        let mut inputs = BoundInputs::default();
        inputs.add(&self.manifest_input, results)?;
        let [file] = inputs.files.as_mut_slice() else {
            return Err(protocol("native symlink tree requires one bound manifest"));
        };
        if file.digest() != self.manifest.digest() || !inputs.directories.is_empty() {
            return Err(protocol(
                "native symlink tree input manifest differs from its recipe",
            ));
        }
        *file = file.clone().with_executable(false);
        let tree = ReapiInputTree::from_worker_recipe_with_entries(
            inputs.files,
            inputs.directories,
            RECIPE_PATH,
            &self.recipe,
            WORKER_PATH,
            &self.tool,
        )
        .map_err(command_error)?;
        Ok(LookupAction::new(
            BoundAction {
                command: self.command.clone(),
                tree,
                sources: inputs.sources,
                generated: inputs.generated,
                local: inputs.local,
            },
            Some(Box::new(NativeSupportCompletion::SymlinkTree {
                expected: self.expected.clone(),
                manifest: self.manifest.clone(),
            })),
        ))
    }
}

struct TreeRecipe<'a> {
    root: &'a str,
    bytes: Vec<u8>,
    rows: u32,
    nodes: BTreeMap<String, ExpectedRunfilesNode>,
}

impl<'a> TreeRecipe<'a> {
    fn new(root: &'a str) -> Self {
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        Self {
            root,
            bytes,
            rows: 0,
            nodes: BTreeMap::new(),
        }
    }

    fn append(&mut self, path: &str, node: RunfilesTreeNode<'_>) -> Result<(), Arc<str>> {
        if !valid_worker_path(path) || !valid_worker_path(&format!("{}/{path}", self.root)) {
            return Err("invalid native symlink tree entry path".into());
        }
        let (kind, target, expected) = match node {
            RunfilesTreeNode::Directory => (0, None, ExpectedRunfilesNode::Directory),
            RunfilesTreeNode::EmptyFile => (1, None, ExpectedRunfilesNode::EmptyFile),
            RunfilesTreeNode::Link(target) => {
                validate_worker_target(self.root, path, target)
                    .map_err(|error| Arc::<str>::from(error.to_string()))?;
                (
                    2,
                    Some(target),
                    ExpectedRunfilesNode::Symlink(target.to_owned()),
                )
            }
        };
        if self.nodes.insert(path.to_owned(), expected).is_some() {
            return Err("duplicate native symlink tree entry".into());
        }
        if path == "MANIFEST" {
            // The worker creates this last from the separately bound manifest path.
            return Ok(());
        }
        let row_bytes = 1 + 2 + path.len() + target.map_or(0, |target| 2 + target.len());
        if self.rows == MAX_ROWS || row_bytes > MAX_BYTES - self.bytes.len() {
            return Err("native symlink tree recipe exceeds its row or byte bound".into());
        }
        self.bytes.push(kind);
        for field in std::iter::once(path).chain(target) {
            self.bytes
                .extend_from_slice(&(field.len() as u16).to_le_bytes());
            self.bytes.extend_from_slice(field.as_bytes());
        }
        self.rows += 1;
        Ok(())
    }

    fn finish(mut self) -> Result<(ReapiBlob, RunfilesSymlinkExpectation), RemoteExecutionError> {
        if !matches!(
            self.nodes.get("MANIFEST"),
            Some(ExpectedRunfilesNode::Symlink(_))
        ) {
            return Err(protocol(
                "native symlink tree lacks its public manifest link",
            ));
        }
        self.bytes[8..12].copy_from_slice(&self.rows.to_le_bytes());
        Ok((
            ReapiBlob::from_bytes(self.bytes),
            RunfilesSymlinkExpectation {
                root: self.root.to_owned(),
                nodes: self.nodes,
            },
        ))
    }
}
