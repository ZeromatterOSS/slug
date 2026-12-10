//! Bound runfiles manifests rendered by the pinned native support worker.

use slug_build_api_v2::RunfilesSupportActionSpec;

use super::native_support_worker::WORKER_PATH;
use super::*;
use crate::action_cache::valid_worker_path;

const MAPPING_RECIPE_PATH: &str = "__slug_native_support__/repo_mapping";
const SOURCE_RECIPE_PATH: &str = "__slug_native_support__/source_manifest";
const MAPPING_MAGIC: &[u8; 8] = b"SLUGRM\x01\0";
const SOURCE_MAGIC: &[u8; 8] = b"SLUGSM\x01\0";
const MAX_ROWS: u32 = 65_536;
const MAX_FIELD_BYTES: usize = 4095;
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct RunfilesManifestTemplate {
    command: ReapiCommand,
    input: ReapiInputTree,
    expected: ReapiDigest,
}

impl RunfilesManifestTemplate {
    pub(super) fn prepare(
        inputs: &PreparedActionChainInputs,
        index: usize,
        action: &slug_analysis_v2::ConfiguredAction,
        spec: &RunfilesSupportActionSpec,
        output: &ActionOutput,
        reference_bytes: &[u8],
        tool: &ReapiBlob,
        defaults: &BTreeMap<String, String>,
    ) -> Result<Self, RemoteExecutionError> {
        let path = output.path();
        if !valid_worker_path(path) || reference_bytes.len() > MAX_BYTES {
            return Err(command_error(
                "runfiles manifest exceeds native worker bounds",
            ));
        }
        let (recipe_path, operation, recipe) = match spec {
            RunfilesSupportActionSpec::RepoMappingManifest { .. } => (
                MAPPING_RECIPE_PATH,
                "repo-mapping-manifest",
                encode_mapping(spec)?,
            ),
            RunfilesSupportActionSpec::SourceSymlinkManifest { .. } => (
                SOURCE_RECIPE_PATH,
                "source-symlink-manifest",
                encode_source_manifest(inputs, index, output)?,
            ),
            _ => return Err(protocol("unsupported runfiles manifest worker family")),
        };
        validate_paths([WORKER_PATH, recipe_path, path].into_iter())?;
        let input = ReapiInputTree::from_worker_recipe(recipe_path, recipe, WORKER_PATH, tool)
            .map_err(command_error)?;
        let command = native_support_worker::command(
            action.context(),
            defaults,
            [operation.to_owned(), path.to_owned()],
            path,
        )?;
        Ok(Self {
            command,
            input,
            expected: ReapiDigest::of_bytes(reference_bytes),
        })
    }

    pub(super) fn bind(&self) -> LookupAction {
        LookupAction::new(
            BoundAction {
                command: self.command.clone(),
                tree: self.input.clone(),
                sources: BTreeMap::new(),
                generated: BTreeSet::new(),
                local: BTreeMap::new(),
            },
            Some(Box::new(NativeSupportCompletion::Manifest(
                self.expected.clone(),
            ))),
        )
    }
}

struct ManifestRecipe {
    bytes: Vec<u8>,
    rows: u32,
}

impl ManifestRecipe {
    fn new(magic: &[u8; 8]) -> Self {
        let mut bytes = magic.to_vec();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        Self { bytes, rows: 0 }
    }

    fn append(&mut self, fields: &[&str]) -> Result<(), Arc<str>> {
        if self.rows == MAX_ROWS {
            return Err("runfiles manifest recipe exceeds its row bound".into());
        }
        for field in fields {
            let len = field.len();
            if len > MAX_FIELD_BYTES || field.contains('\0') {
                return Err("invalid field in the runfiles manifest recipe".into());
            }
            if len + 2 > MAX_BYTES - self.bytes.len() {
                return Err("runfiles manifest recipe exceeds its byte bound".into());
            }
            self.bytes.extend_from_slice(&(len as u16).to_le_bytes());
            self.bytes.extend_from_slice(field.as_bytes());
        }
        self.rows += 1;
        Ok(())
    }

    fn finish(mut self) -> Vec<u8> {
        self.bytes[8..12].copy_from_slice(&self.rows.to_le_bytes());
        self.bytes
    }
}

fn encode_mapping(spec: &RunfilesSupportActionSpec) -> Result<Vec<u8>, RemoteExecutionError> {
    struct MappingRecipeError(Arc<str>);
    impl From<slug_build_api_v2::RunfilesManifestError> for MappingRecipeError {
        fn from(error: slug_build_api_v2::RunfilesManifestError) -> Self {
            Self(error.to_string().into())
        }
    }

    let mut recipe = ManifestRecipe::new(MAPPING_MAGIC);
    spec.visit_repo_mapping_manifest_rows(|source, apparent, canonical| {
        let fields = [source, apparent, canonical];
        if apparent.is_empty()
            || canonical.is_empty()
            || fields.iter().any(|field| field.contains([',', '\n', '\r']))
        {
            return Err(MappingRecipeError(
                "invalid field in the repository mapping recipe".into(),
            ));
        }
        recipe.append(&fields).map_err(MappingRecipeError)
    })
    .map_err(|error: MappingRecipeError| command_error(error.0))?;
    Ok(recipe.finish())
}

fn encode_source_manifest(
    inputs: &PreparedActionChainInputs,
    index: usize,
    output: &ActionOutput,
) -> Result<Vec<u8>, RemoteExecutionError> {
    let mut recipe = ManifestRecipe::new(SOURCE_MAGIC);
    let exact_output = inputs
        .visit_source_symlink_manifest_rows(index, |logical, target| {
            if logical
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | ".."))
                || target.is_some_and(|path| !path.starts_with('/'))
            {
                return Err("invalid path in the source manifest recipe".into());
            }
            recipe.append(&[logical, target.unwrap_or_default()])
        })
        .map_err(command_error)?;
    if exact_output != output {
        return Err(protocol(
            "source manifest worker recipe has a different output owner",
        ));
    }
    Ok(recipe.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_mapping_completion_requires_exact_bytes_and_mode() {
        let expected = ReapiDigest::of_bytes(b",visible,canonical\n");
        for (digest, executable, accepted) in [
            (expected.clone(), false, true),
            (expected.clone(), true, false),
            (ReapiDigest::of_bytes(b",wrong,canonical\n"), false, false),
        ] {
            let result = RemoteExecutionResult {
                action_digest: ReapiDigest::of_bytes(b"action"),
                platform_properties: BTreeMap::new(),
                result: ActionResult::new(vec![GeneratedOutput::new(
                    "example.repo_mapping".to_owned(),
                    digest,
                    executable,
                )]),
                output_blobs: BTreeMap::new(),
                evidence: ExecutionEvidence::reapi("verified worker fixture"),
            };
            assert_eq!(
                NativeSupportCompletion::Manifest(expected.clone())
                    .complete(result)
                    .is_ok(),
                accepted
            );
        }
    }
}
