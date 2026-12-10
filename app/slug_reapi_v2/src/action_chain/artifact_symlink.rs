//! Resolved artifact aliases retain their terminal byte authority within one session.

use super::*;
use crate::action_cache::ArtifactSymlinkExpectation;
use crate::action_cache::valid_worker_path;
use crate::source_spawn::configured_platform_properties;

const WORKER_PATH: &str = "__slug_native_support__/worker";
const WORKER_PLATFORM_PROPERTY: &str = "slug-native-support-abi";
const WORKER_ABI: &str = "linux-x86_64-v1";
const MAX_WORKER_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn pinned_worker(
    image: Vec<u8>,
    expected: &ReapiDigest,
) -> Result<ReapiBlob, RemoteExecutionError> {
    if !(64..=MAX_WORKER_BYTES).contains(&image.len()) || !static_linux_x86_64(&image) {
        return Err(command_error(
            "native support worker requires a bounded static Linux x86_64 ELF",
        ));
    }
    let blob = ReapiBlob::from_bytes(image);
    if blob.digest() != expected {
        return Err(command_error(
            "native support worker differs from its pinned digest",
        ));
    }
    Ok(blob)
}

fn static_linux_x86_64(image: &[u8]) -> bool {
    if &image[..7] != b"\x7fELF\x02\x01\x01" || image[16..20] != [2, 0, 62, 0] {
        return false;
    }
    let offset = u64::from_le_bytes(image[32..40].try_into().unwrap());
    let count = usize::from(u16::from_le_bytes(image[56..58].try_into().unwrap()));
    if image[54..56] != [56, 0] || !(1..=128).contains(&count) || offset < 64 {
        return false;
    }
    let Some(headers) = usize::try_from(offset)
        .ok()
        .and_then(|start| image.get(start..start.checked_add(56 * count)?))
    else {
        return false;
    };
    let mut executable_load = false;
    for entry in headers.chunks_exact(56) {
        let kind = u32::from_le_bytes(entry[..4].try_into().unwrap());
        if matches!(kind, 2 | 3) {
            return false;
        }
        executable_load |= kind == 1 && entry[4] & 1 != 0;
    }
    executable_load
}

#[derive(Debug, Clone)]
pub(super) enum FileBacking {
    Source(usize),
    GeneratedCas,
    Local(Arc<[u8]>),
}

/// A completed typed alias. Its regular bytes retain their original authority.
#[derive(Debug, Clone)]
pub struct ArtifactSymlinkResult {
    output: ActionOutput,
    digest: ReapiDigest,
    executable: bool,
    backing: FileBacking,
    receipt: Option<Arc<RemoteExecutionResult>>,
}
impl ArtifactSymlinkResult {
    pub fn output(&self) -> &ActionOutput {
        &self.output
    }
    pub fn digest(&self) -> &ReapiDigest {
        &self.digest
    }
    /// Effective target status, distinct from the consumer's executable FileNode policy.
    pub fn is_executable(&self) -> bool {
        self.executable
    }
    pub fn worker_receipt(&self) -> Option<&RemoteExecutionResult> {
        self.receipt.as_deref()
    }
    pub(super) fn backing(&self) -> &FileBacking {
        &self.backing
    }
}

pub(super) struct ArtifactSymlinkTemplate {
    output: ActionOutput,
    input: Binding,
    require_executable: bool,
    source_executable: Option<bool>,
    worker: Option<WorkerCommand>,
}
struct WorkerCommand {
    tool: ReapiBlob,
    command: ReapiCommand,
    expected: ArtifactSymlinkExpectation,
}

pub(super) struct PendingArtifactSymlink {
    alias: ArtifactSymlinkResult,
    pub(super) expected: ArtifactSymlinkExpectation,
}

impl PendingArtifactSymlink {
    pub(super) async fn verify_generated_target(
        &self,
        session: &ActionChainReapiSession,
    ) -> Result<(), RemoteExecutionError> {
        verify_generated_target(&self.alias, session).await
    }

    pub(super) fn complete(
        mut self,
        receipt: RemoteExecutionResult,
    ) -> Result<ActionChainStepResult, RemoteExecutionError> {
        let link = receipt
            .result
            .artifact_symlink()
            .ok_or_else(|| protocol("artifact alias lacks verified worker output"))?;
        if link.path() != self.expected.path() || link.target() != self.expected.target() {
            return Err(protocol(
                "artifact alias receipt differs from the staged command",
            ));
        }
        self.alias.receipt = Some(Arc::new(receipt));
        Ok(ActionChainStepResult::ArtifactSymlink(self.alias))
    }
}

impl ArtifactSymlinkTemplate {
    pub(super) fn new(
        prepared: slug_core_v2::runtime::PreparedArtifactSymlink,
        input: Binding,
    ) -> Self {
        Self {
            output: prepared.output().clone(),
            input,
            require_executable: prepared.require_executable(),
            source_executable: prepared.source_executable(),
            worker: None,
        }
    }

    pub(super) fn with_worker(
        mut self,
        tool: &ReapiBlob,
        context: &slug_analysis_v2::ConfiguredActionOwnerContext,
        defaults: &BTreeMap<String, String>,
    ) -> Result<Self, RemoteExecutionError> {
        let input = self.input.path();
        let output = self.output.path();
        if !valid_worker_path(input) || !valid_worker_path(output) {
            return Err(command_error(
                "artifact alias exec path is unsupported by the native worker",
            ));
        }
        validate_paths([input, output, WORKER_PATH].into_iter())?;
        let relative = relative_target(input, output)?;
        let expected = ArtifactSymlinkExpectation::new(output.to_owned(), relative);
        let mut properties =
            configured_platform_properties(context, defaults).map_err(command_error)?;
        if let Some(previous) =
            properties.insert(WORKER_PLATFORM_PROPERTY.to_owned(), WORKER_ABI.to_owned())
            && previous != WORKER_ABI
        {
            return Err(command_error(
                "selected platform conflicts with native support worker ABI",
            ));
        }
        let mode = if self.require_executable {
            "executable"
        } else {
            "plain"
        };
        let command = ReapiCommand {
            argv: [WORKER_PATH, "artifact-symlink", input, output, mode]
                .map(str::to_owned)
                .into(),
            env: BTreeMap::new(),
            output_files: vec![output.to_owned()],
            output_directories: Vec::new(),
            platform_properties: properties,
        };
        self.worker = Some(WorkerCommand {
            tool: tool.clone(),
            command,
            expected,
        });
        Ok(self)
    }

    pub(super) fn uses_worker(&self) -> bool {
        self.worker.is_some()
    }

    pub(super) fn bind_worker(
        &self,
        results: &[ActionChainStepResult],
    ) -> Result<(BoundAction, PendingArtifactSymlink), RemoteExecutionError> {
        let worker = self
            .worker
            .as_ref()
            .ok_or_else(|| protocol("missing artifact alias worker"))?;
        let alias = self.resolve(results)?;
        let mut bound = BoundInputs::default();
        match &alias.backing {
            FileBacking::Source(index) => {
                bound.sources.insert(alias.digest.clone(), *index);
            }
            FileBacking::GeneratedCas => {
                bound.generated.insert(alias.digest.clone());
            }
            FileBacking::Local(bytes) => {
                bound.local.insert(alias.digest.clone(), bytes.clone());
            }
        }
        let entry = ReapiInputTreeEntry::new(
            self.input.path(),
            alias.digest.clone(),
            InputTreeEntryKind::Input,
        )
        .with_executable(alias.executable);
        let tree =
            ReapiInputTree::from_entries_with_inline_tool([entry], WORKER_PATH, &worker.tool)
                .map_err(command_error)?;
        Ok((
            BoundAction {
                command: worker.command.clone(),
                tree,
                sources: bound.sources,
                generated: bound.generated,
                local: bound.local,
            },
            PendingArtifactSymlink {
                alias,
                expected: worker.expected.clone(),
            },
        ))
    }

    pub(super) fn resolve(
        &self,
        results: &[ActionChainStepResult],
    ) -> Result<ArtifactSymlinkResult, RemoteExecutionError> {
        let (digest, executable, backing) = match &self.input {
            Binding::Source { digest, index, .. } => (
                digest.clone(),
                self.source_executable
                    .ok_or_else(|| protocol("alias source lacks observed permissions"))?,
                FileBacking::Source(*index),
            ),
            Binding::Generated {
                producer, output, ..
            } if output.kind() == ActionOutputKind::File => {
                let result = results
                    .get(*producer)
                    .ok_or_else(|| protocol("alias target has not completed in this attempt"))?;
                if let ActionChainStepResult::ArtifactSymlink(alias) = result {
                    if alias.output() != output {
                        return Err(protocol("alias target differs from declared producer"));
                    }
                    (
                        alias.digest.clone(),
                        alias.executable,
                        alias.backing.clone(),
                    )
                } else if let Some(file) = result.local_file() {
                    if file.output() != output {
                        return Err(protocol(
                            "alias manifest target differs from declared producer",
                        ));
                    }
                    // Generated local files follow the existing 0555 output policy.
                    (
                        file.digest().clone(),
                        true,
                        FileBacking::Local(file.bytes.clone()),
                    )
                } else {
                    let remote = result
                        .remote()
                        .ok_or_else(|| protocol("alias target is not a completed regular file"))?;
                    let file = remote
                        .result
                        .output_files()
                        .iter()
                        .find(|file| file.path() == output.path())
                        .ok_or_else(|| protocol("alias target is absent from verified producer"))?;
                    // Bazel RemoteActionFileSystem treats remote-only files executable;
                    // its raw output mode is not an executable-alias rejection gate.
                    (file.digest().clone(), true, FileBacking::GeneratedCas)
                }
            }
            _ => return Err(protocol("unsupported artifact alias input kind")),
        };
        if self.require_executable && !executable {
            return Err(command_error("artifact symlink target is not executable"));
        }
        Ok(ArtifactSymlinkResult {
            output: self.output.clone(),
            digest,
            executable,
            backing,
            receipt: None,
        })
    }
}

pub(super) async fn stage(
    template: &ArtifactSymlinkTemplate,
    session: &ActionChainReapiSession,
) -> Result<ActionChainStepResult, RemoteExecutionError> {
    let result = template.resolve(&session.results)?;
    verify_generated_target(&result, session).await?;
    Ok(ActionChainStepResult::ArtifactSymlink(result))
}

async fn verify_generated_target(
    result: &ArtifactSymlinkResult,
    session: &ActionChainReapiSession,
) -> Result<(), RemoteExecutionError> {
    if matches!(result.backing, FileBacking::GeneratedCas) {
        let required = BTreeSet::from([result.digest.clone()]);
        if !session
            .cache
            .find_missing(&required)
            .await
            .map_err(cache_error)?
            .is_empty()
        {
            return Err(RemoteExecutionError::MissingBlobData {
                digest: result.digest.clone(),
            });
        }
        session
            .cache
            .read_blob_verified(&result.digest, |_| Ok(()))
            .await
            .map_err(cache_error)?;
    }
    Ok(())
}

fn relative_target(input: &str, output: &str) -> Result<String, RemoteExecutionError> {
    let parent = output.rsplit_once('/').map_or("", |(parent, _)| parent);
    let mut base = parent.split('/').filter(|part| !part.is_empty()).peekable();
    let mut target = input.split('/').peekable();
    while base.peek().is_some() && base.peek() == target.peek() {
        base.next();
        target.next();
    }
    let relative = base
        .map(|_| "..")
        .chain(target)
        .collect::<Vec<_>>()
        .join("/");
    if relative.is_empty() || relative.len() >= 4096 {
        return Err(command_error(
            "artifact alias worker target exceeds path bounds",
        ));
    }
    Ok(relative)
}

#[cfg(test)]
mod tests;
