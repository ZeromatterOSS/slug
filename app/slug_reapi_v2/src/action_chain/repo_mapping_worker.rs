//! Bound repository mappings rendered by the pinned native support worker.

use slug_build_api_v2::RunfilesSupportActionSpec;

use super::native_support_worker::WORKER_PATH;
use super::*;
use crate::action_cache::valid_worker_path;

const RECIPE_PATH: &str = "__slug_native_support__/repo_mapping";
const MAGIC: &[u8; 8] = b"SLUGRM\x01\0";
const MAX_ROWS: u32 = 65_536;
const MAX_FIELD_BYTES: usize = 4095;
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct RepoMappingTemplate {
    command: ReapiCommand,
    input: ReapiInputTree,
    expected: ReapiDigest,
}

impl RepoMappingTemplate {
    pub(super) fn prepare(
        spec: &RunfilesSupportActionSpec,
        output: &ActionOutput,
        reference_bytes: &[u8],
        tool: &ReapiBlob,
        context: &slug_analysis_v2::ConfiguredActionOwnerContext,
        defaults: &BTreeMap<String, String>,
    ) -> Result<Self, RemoteExecutionError> {
        let path = output.path();
        if !valid_worker_path(path) || reference_bytes.len() > MAX_BYTES {
            return Err(command_error(
                "repository mapping manifest exceeds native worker bounds",
            ));
        }
        validate_paths([WORKER_PATH, RECIPE_PATH, path].into_iter())?;
        let recipe = encode_recipe(spec)?;
        let input = ReapiInputTree::from_worker_recipe(RECIPE_PATH, recipe, WORKER_PATH, tool)
            .map_err(command_error)?;
        let command = native_support_worker::command(
            context,
            defaults,
            ["repo-mapping-manifest".to_owned(), path.to_owned()],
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
            Some(Box::new(NativeSupportCompletion::RepoMapping(
                self.expected.clone(),
            ))),
        )
    }
}

fn encode_recipe(spec: &RunfilesSupportActionSpec) -> Result<Vec<u8>, RemoteExecutionError> {
    struct RecipeError(String);
    impl From<slug_build_api_v2::RunfilesManifestError> for RecipeError {
        fn from(error: slug_build_api_v2::RunfilesManifestError) -> Self {
            Self(error.to_string())
        }
    }

    let mut recipe = MAGIC.to_vec();
    recipe.extend_from_slice(&0u32.to_le_bytes());
    let mut count = 0;
    spec.visit_repo_mapping_manifest_rows(|source, apparent, canonical| {
        if count == MAX_ROWS {
            return Err(RecipeError(
                "repository mapping recipe exceeds its row bound".into(),
            ));
        }
        for (index, field) in [source, apparent, canonical].into_iter().enumerate() {
            let len = field.len();
            if (index != 0 && field.is_empty())
                || len > MAX_FIELD_BYTES
                || field.contains([',', '\n', '\r', '\0'])
            {
                return Err(RecipeError(
                    "invalid field in the repository mapping recipe".into(),
                ));
            }
            if len + 2 > MAX_BYTES - recipe.len() {
                return Err(RecipeError(
                    "repository mapping recipe exceeds its byte bound".into(),
                ));
            }
            recipe.extend_from_slice(&(len as u16).to_le_bytes());
            recipe.extend_from_slice(field.as_bytes());
        }
        count += 1;
        Ok(())
    })
    .map_err(|error: RecipeError| command_error(error.0))?;
    recipe[MAGIC.len()..MAGIC.len() + 4].copy_from_slice(&count.to_le_bytes());
    Ok(recipe)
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
                NativeSupportCompletion::RepoMapping(expected.clone())
                    .complete(result)
                    .is_ok(),
                accepted
            );
        }
    }
}
