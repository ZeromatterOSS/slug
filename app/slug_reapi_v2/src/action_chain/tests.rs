use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use prost::Message;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_core_v2::runtime::AcceptedCommand;
use slug_core_v2::runtime::ActionChainResult;
use slug_core_v2::runtime::BuildCommandError;
use slug_core_v2::runtime::BzlmodCommandPolicyKey;
use slug_core_v2::runtime::BzlmodEnvironmentPolicyKey;
use slug_core_v2::runtime::LockfileMode;
use slug_core_v2::runtime::ProcessHostOwner;
use slug_core_v2::runtime::TargetPattern;
use slug_core_v2::runtime::TerminalOutput;
use slug_core_v2::runtime::WorkspaceRuntime;

use super::*;

#[path = "../../../slug_core_v2/src/runtime/source_staging/test_workspace.rs"]
pub(super) mod fixture;

use crate::cas_fixture;

pub(super) const DEFS: &str = r#"def _resources(os, count):
    fail('real-chain-resource-must-not-execute')
def _impl(ctx):
    seed = ctx.actions.declare_file('seed')
    file = ctx.actions.declare_file('file')
    tree = ctx.actions.declare_directory('tree')
    empty = ctx.actions.declare_directory('emptytree')
    done = ctx.actions.declare_file('done')
    result_tree = ctx.actions.declare_directory('result_tree')
    ctx.actions.write(seed, 'seed')
    ctx.actions.run(resource_set=_resources, executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], inputs=[seed, ctx.attr.input[DefaultInfo].files.to_list()[0]], outputs=[file, tree, empty], arguments=['produce', file.path])
    args = ctx.actions.args()
    args.add('consume')
    args.add(file.path)
    args.use_param_file('@%s', use_always = True)
    args.set_param_file_format('multiline')
    ctx.actions.run(resource_set=_resources, executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], inputs=[file, tree, empty, ctx.attr.input[DefaultInfo].files.to_list()[0]], outputs=[done, result_tree], arguments=[args])
    return [DefaultInfo(files=depset([done]))]
stage = rule(implementation=_impl, attrs={'input':attr.label(allow_single_file=True), 'tool':attr.label(allow_single_file=True)})
"#;

pub(super) const TOOL: &str = r#"#!/bin/sh
set -eu
if [ "$1" = produce ]; then
  out=${2%/*}
  [ "$(/bin/cat "$out/seed")" = seed ]
  [ -d "$out/tree" ] && [ -d "$out/emptytree" ]
  /bin/mkdir -p "$out/tree/nested" "$out/tree/empty"
  /bin/cat input > "$out/tree/nested/value"
  /bin/cat input > "$out/file"
  /bin/chmod 0644 "$out/tree/nested/value" "$out/file"
else
  exec 3< "${1#@}"
  read step <&3
  read file <&3
  out=${file%/*}
  [ "$step" = consume ]
  [ -x "$out/file" ] && [ -x "$out/tree/nested/value" ]
  [ -d "$out/emptytree" ] && [ -d "$out/result_tree" ] && [ ! -e "$out/tree/empty" ]
  /bin/cat "$out/file" "$out/tree/nested/value" input > "$out/done"
fi
"#;

pub(super) struct Workspace {
    pub(super) root: PathBuf,
    pub(super) runtime: WorkspaceRuntime,
    pub(super) owner: ConfiguredTargetKey,
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Workspace {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "slug-action-chain-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fixture::write(&root);
        std::fs::write(root.join("defs.bzl"), DEFS).unwrap();
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::write(root.join("tools/tool"), TOOL).unwrap();
        let build = std::fs::read_to_string(root.join("BUILD.bazel"))
            .unwrap()
            .replace("'tool'", "'tools/tool'");
        std::fs::write(root.join("BUILD.bazel"), build).unwrap();
        let runtime = WorkspaceRuntime::new(&root, ProcessHostOwner::native()).unwrap();
        let mut owner = None;
        drop(
            runtime
                .build_command_with_repository_environment(
                    &[TargetPattern::parse("//:one").unwrap()],
                    BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                    BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                    LockfileMode::Update,
                    &[format!("file://{}/empty-registry", root.display())],
                    Default::default(),
                    Default::default(),
                )
                .unwrap()
                .project(|value| {
                    owner = value
                        .as_ref()
                        .as_ref()
                        .unwrap()
                        .analyses()
                        .find_map(|node| {
                            node.configured_target_key()
                                .filter(|key| key.label().target().as_str() == "one")
                                .cloned()
                        });
                    TerminalOutput::new(0, String::new(), String::new())
                }),
        );
        Self {
            root,
            runtime,
            owner: owner.unwrap(),
        }
    }

    fn prepare(&self) -> slug_core_v2::runtime::NativeActionChainInputs {
        let accepted = self
            .runtime
            .prepare_native_action_chain_inputs_with_repository_environment(
                &[TargetPattern::parse("//:one").unwrap()],
                self.owner.clone(),
                2,
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[format!("file://{}/empty-registry", self.root.display())],
                Default::default(),
                Default::default(),
            )
            .unwrap();
        let mut prepared = None;
        drop(accepted.project(|value| {
            prepared = Some(value.clone());
            TerminalOutput::new(0, String::new(), String::new())
        }));
        prepared.unwrap()
    }

    fn run<T: ActionChainTransport>(
        &self,
        transport: &T,
    ) -> Result<AcceptedCommand<ActionChainResult<T::Output>>, BuildCommandError> {
        self.runtime
            .execute_action_chain_with_repository_environment(
                &[TargetPattern::parse("//:one").unwrap()],
                self.owner.clone(),
                2,
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[format!("file://{}/empty-registry", self.root.display())],
                Default::default(),
                Default::default(),
                transport,
            )
    }

    fn assert_no_outputs(&self) {
        for output in [
            "seed",
            "file",
            "tree",
            "emptytree",
            "done",
            "result_tree",
            "done-0.params",
        ] {
            assert!(
                !self.root.join(output).exists(),
                "source workspace must not contain raw output {output}"
            );
            assert!(
                !self
                    .root
                    .join(crate::test_roots::owner_path(&self.owner, output))
                    .exists(),
                "unexpected local {output}"
            );
        }
    }
}

#[test]
fn whole_chain_preflight_rejects_downstream_policy_and_empty_tree_param_collision() {
    let workspace = Workspace::new();
    let transport = ActionChainReapiTransport::new(
        RemoteConfig::from_args(&["--remote_executor=grpc://127.0.0.1:1"]).unwrap(),
    )
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert_eq!(
        Template::prepare(
            &workspace.prepare(),
            &Default::default(),
            &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
            None,
        )
        .unwrap()
        .len(),
        3
    );
    for (defs, expected) in [
        (
            DEFS.replace(
                "outputs=[done, result_tree],",
                "outputs=[done, result_tree], execution_requirements={'no-remote':'1'},",
            ),
            "execution requirements",
        ),
        (
            DEFS.replace(
                "declare_directory('emptytree')",
                "declare_directory('done-0.params')",
            ),
            "namespace conflict",
        ),
        (
            DEFS.replace("use_always = True", "use_always = False")
                .replace("args.add('consume')", "args.add('x' * 32768)")
                .replace(
                    "declare_directory('emptytree')",
                    "declare_directory('done-0.params')",
                ),
            "namespace conflict",
        ),
    ] {
        std::fs::write(workspace.root.join("defs.bzl"), defs).unwrap();
        let error = match runtime.block_on(transport.start(
            workspace.prepare(),
            &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
        )) {
            Err(error) => error,
            Ok(_) => panic!("invalid downstream action opened a session"),
        };
        assert!(matches!(error, RemoteExecutionError::Command(_)), "{error}");
        assert!(
            error.to_string().to_lowercase().contains(expected),
            "{error}"
        );
    }
    std::fs::write(workspace.root.join("defs.bzl"), DEFS).unwrap();
    assert_eq!(
        Template::prepare(
            &workspace.prepare(),
            &Default::default(),
            &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
            None,
        )
        .unwrap()
        .len(),
        3
    );
    workspace.assert_no_outputs();
}

#[test]
fn whole_chain_preflight_projects_inline_and_spilled_conditional_args() {
    let workspace = Workspace::new();
    let conditional = DEFS.replace("use_always = True", "use_always = False");
    let long = "x".repeat(32_768);
    for step in ["consume", &long] {
        std::fs::write(
            workspace.root.join("defs.bzl"),
            conditional.replace("args.add('consume')", &format!("args.add('{step}')")),
        )
        .unwrap();
        let prepared = workspace.prepare();
        let mut templates = Template::prepare(
            &prepared,
            &Default::default(),
            &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
            None,
        )
        .unwrap();
        let Template::Spawn {
            command, expanded, ..
        } = templates.pop().unwrap()
        else {
            panic!("selected consumer must be a Spawn");
        };
        let file = command.output_files[0].strip_suffix("/done").unwrap();
        let input = format!("{file}/file");
        if step == "consume" {
            assert_eq!(&command.argv[1..], [step, &input]);
            assert!(expanded.param_files().is_empty());
        } else {
            let [params] = expanded.param_files() else {
                panic!("long Args must spill once");
            };
            assert_eq!(params.path(), format!("{file}/done-0.params"));
            assert_eq!(&command.argv[1..], [format!("@{}", params.path())]);
            assert_eq!(params.bytes(), format!("{step}\n{input}\n").as_bytes());
        }
    }
    workspace.assert_no_outputs();
}

#[test]
fn empty_tree_namespace_rejects_descendants_and_outputs_but_allows_siblings() {
    let workspace = Workspace::new();
    let mut templates = Template::prepare(
        &workspace.prepare(),
        &Default::default(),
        &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
        None,
    )
    .unwrap();
    let Template::Spawn {
        mut command,
        expanded,
        ..
    } = templates.pop().unwrap()
    else {
        panic!("selected consumer must be a Spawn");
    };
    command.output_directories.clear();
    for (sources, output, conflict) in [
        (&[][..], "tree/child", true),
        (&[][..], "tree", true),
        (&["tree/file"][..], "done", true),
        (&[][..], "tree.other", false),
        (&["tree.other"][..], "tree/child", true),
    ] {
        // An empty tree has a namespace even before producer contents exist.
        let mut inputs = vec![Binding::Generated {
            producer: 0,
            path: "tree".to_owned(),
            output: ActionOutput::new(
                crate::test_roots::root(),
                "tree",
                ActionOutputKind::Directory,
            ),
        }];
        inputs.extend(sources.iter().map(|path| Binding::Source {
            path: (*path).to_owned(),
            digest: ReapiDigest::of_bytes(b""),
            index: 0,
        }));
        command.output_files = vec![output.to_owned()];
        let result = validate_namespaces(&inputs, &expanded, &command);
        assert_eq!(result.is_err(), conflict, "{sources:?} -> {output}");
    }
}

fn decoded_directory(tree: &ReapiInputTree, digest: &ReapiDigest) -> crate::proto::Directory {
    let blob = tree
        .directory_blobs()
        .iter()
        .find(|blob| blob.digest() == digest)
        .unwrap();
    crate::proto::Directory::decode(blob.data()).unwrap()
}

fn check_projection(session: &ActionChainReapiSession, index: usize) {
    if index == 0 {
        return;
    }
    let root = session.inputs.plan().unwrap().actions()[index]
        .action()
        .outputs()[0]
        .root()
        .clone();
    let path = |relative: &str| format!("{}/{relative}", root.path());
    let bound = session.templates[index].bind(&session.results).unwrap();
    for blob in bound.tree.directory_blobs() {
        let directory = crate::proto::Directory::decode(blob.data()).unwrap();
        assert!(directory.files.iter().all(|file| file.is_executable));
    }
    if index == 1 {
        assert_eq!(bound.tree.directories(), ["emptytree", "tree"].map(path));
    } else {
        assert_eq!(
            bound.tree.directories(),
            ["emptytree", "result_tree", "tree"].map(path)
        );
        let mut parent = decoded_directory(&bound.tree, bound.tree.root_digest());
        for component in root.path().split('/') {
            let child = parent
                .directories
                .iter()
                .find(|child| child.name == component)
                .unwrap();
            parent = decoded_directory(
                &bound.tree,
                &crate::executor::digest_from_proto(child.digest.as_ref().unwrap()).unwrap(),
            );
        }
        let node = parent
            .directories
            .iter()
            .find(|node| node.name == "tree")
            .unwrap();
        let digest = crate::executor::digest_from_proto(node.digest.as_ref().unwrap()).unwrap();
        let tree = decoded_directory(&bound.tree, &digest);
        assert_eq!(
            tree.directories
                .iter()
                .map(|node| node.name.as_str())
                .collect::<Vec<_>>(),
            ["nested"]
        );
        assert_eq!(bound.tree.inline_blobs().len(), 1);
        assert_eq!(
            bound.tree.inline_blobs()[0].data(),
            format!("consume\n{}\n", path("file")).as_bytes()
        );
        let source = bound
            .sources
            .keys()
            .find(|digest| bound.generated.contains(*digest));
        assert!(
            source.is_some(),
            "generated and source provenance must share content"
        );
    }
}

#[derive(Clone, Copy)]
enum CasMutation {
    Remove,
    Corrupt,
}

fn mutate_completed_blob(digest: &ReapiDigest, mutation: CasMutation) {
    // Require the exact completed payload in both stores before changing either.
    for path in cas_fixture::completed_blob_paths(digest) {
        match mutation {
            CasMutation::Remove => std::fs::remove_file(path).unwrap(),
            CasMutation::Corrupt => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mut permissions = path.metadata().unwrap().permissions();
                    permissions.set_mode(permissions.mode() | 0o200);
                    std::fs::set_permissions(&path, permissions).unwrap();
                }
                std::fs::write(path, vec![b'!'; digest.size_bytes() as usize]).unwrap();
            }
        }
    }
}

struct CheckedTransport {
    inner: ActionChainReapiTransport,
    mutation: Option<CasMutation>,
    hold_source_reader: bool,
    change_source_after_cache_miss: Option<PathBuf>,
    executions: AtomicUsize,
    resource_counters: std::sync::Mutex<Vec<Arc<AtomicUsize>>>,
}
impl CheckedTransport {
    fn assert_resource_zero(&self) {
        for counter in self.resource_counters.lock().unwrap().iter() {
            assert_eq!(
                counter.load(Ordering::SeqCst),
                0,
                "remote chain invoked numeric resource callback"
            );
        }
    }
}
impl ActionChainTransport for CheckedTransport {
    type Session = ActionChainReapiSession;
    type Staged = StagedChainAction;
    type Output = ActionChainRemoteResult;
    type Error = RemoteExecutionError;

    async fn start(
        &self,
        inputs: slug_core_v2::runtime::NativeActionChainInputs,
        args_context: &dyn slug_build_api_v2::ArgsDirectoryContext,
    ) -> Result<Self::Session, Self::Error> {
        let (wrapped, counter) = inputs.with_resource_set_invocation_counter().unwrap();
        assert_eq!(wrapped.metadata(), inputs.metadata());
        let plan = wrapped.plan().unwrap();
        let mut callbacks = 0;
        for step in plan.actions() {
            if let Some(resource) = step
                .action()
                .spawn_spec()
                .and_then(|spawn| spawn.resource_set())
            {
                let error = resource
                    .evaluate(
                        slug_build_api_v2::actions::ResourceSetInputs {
                            os: slug_build_api_v2::actions::ResourceSetOs::Linux,
                            parent_input_count: 2,
                        },
                        &resource_support::Context::default(),
                    )
                    .unwrap_err()
                    .to_string();
                assert!(
                    error.contains("real-chain-resource-must-not-execute"),
                    "{error}"
                );
                callbacks += 1;
            }
        }
        assert_eq!(callbacks, 2);
        drop(plan);
        assert_eq!(counter.load(Ordering::SeqCst), callbacks);
        counter.store(0, Ordering::SeqCst); // only after both genuine calls finish
        self.resource_counters.lock().unwrap().push(counter);
        self.assert_resource_zero();
        let result = self.inner.start(wrapped, args_context).await;
        self.assert_resource_zero();
        result
    }
    async fn stage(
        &self,
        session: &mut Self::Session,
        index: usize,
    ) -> Result<Self::Staged, Self::Error> {
        self.assert_resource_zero();
        check_projection(session, index);
        let _reader = self
            .hold_source_reader
            .then(|| session.inputs.open_source(0).unwrap());
        let result = self.inner.stage(session, index).await;
        self.assert_resource_zero();
        result
    }
    async fn probe_action_cache(
        &self,
        session: &mut Self::Session,
        index: usize,
        staged: Self::Staged,
    ) -> Result<ActionChainCacheProbe<Self::Staged>, Self::Error> {
        self.assert_resource_zero();
        let probe = self
            .inner
            .probe_action_cache(session, index, staged)
            .await?;
        self.assert_resource_zero();
        if matches!(&probe, ActionChainCacheProbe::Miss(_))
            && let Some(path) = &self.change_source_after_cache_miss
        {
            std::fs::write(path, b"changed after Action Cache miss").unwrap();
        }
        Ok(probe)
    }
    async fn execute(
        &self,
        session: &mut Self::Session,
        index: usize,
        staged: Self::Staged,
    ) -> Result<(), Self::Error> {
        self.assert_resource_zero();
        self.executions.fetch_add(1, Ordering::SeqCst);
        let result = self.inner.execute(session, index, staged).await;
        self.assert_resource_zero();
        result?;
        if index == 1 {
            if let Some(mutation) = self.mutation {
                let digest = session.results[1].remote().unwrap().result.output_files()[0].digest();
                mutate_completed_blob(digest, mutation);
                let requested = [digest.clone()].into_iter().collect();
                match mutation {
                    CasMutation::Remove => {
                        // A failed read clears one stale filesystem index. Two
                        // bounded reads cover the fast and slow stores.
                        for _ in 0..2 {
                            session
                                .cache
                                .read_blob_verified(digest, |_| Ok(()))
                                .await
                                .expect_err("removed generated blob must fail verification");
                        }
                        assert_eq!(
                            session.cache.find_missing(&requested).await.unwrap(),
                            requested,
                            "consumer staging must exercise the missing-generated guard"
                        );
                    }
                    CasMutation::Corrupt => {
                        assert!(
                            session
                                .cache
                                .find_missing(&requested)
                                .await
                                .unwrap()
                                .is_empty(),
                            "corrupt content must still be advertised present"
                        );
                    }
                }
            }
        }
        Ok(())
    }
    async fn finish(&self, session: Self::Session) -> Result<Self::Output, Self::Error> {
        self.assert_resource_zero();
        let result = self.inner.finish(session).await;
        self.assert_resource_zero();
        result
    }
}

fn transport(mutation: Option<CasMutation>) -> CheckedTransport {
    let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    CheckedTransport {
        inner: ActionChainReapiTransport::new(
            RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap(),
        )
        .unwrap(),
        mutation,
        hold_source_reader: false,
        change_source_after_cache_miss: None,
        executions: AtomicUsize::new(0),
        resource_counters: std::sync::Mutex::new(Vec::new()),
    }
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink"]
fn nativelink_chain_refuses_readback_while_a_source_reader_is_held() {
    let workspace = Workspace::new();
    let mut transport = transport(None);
    transport.hold_source_reader = true;
    let error = workspace.run(&transport).unwrap_err().to_string();
    assert!(
        error.contains("native source readers are not drained"),
        "{error}"
    );
    assert_eq!(transport.executions.load(Ordering::SeqCst), 0);
    workspace.assert_no_outputs();
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink"]
fn nativelink_chain_rechecks_producer_sources_after_a_cache_miss() {
    let workspace = Workspace::new();
    let source = workspace.root.join("input");
    let mut transport = transport(None);
    transport.change_source_after_cache_miss = Some(source.clone());
    let error = workspace.run(&transport).unwrap_err().to_string();
    assert!(error.contains("changed before execution"), "{error}");
    assert_eq!(
        std::fs::read(source).unwrap(),
        b"changed after Action Cache miss"
    );
    assert_eq!(transport.executions.load(Ordering::SeqCst), 0);
    workspace.assert_no_outputs();
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink and fixture CAS paths"]
fn nativelink_chain_cache_hit_does_not_restore_missing_execution_input() {
    let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    let config = RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap();
    let transport = ActionChainReapiTransport::new(config).unwrap();
    let workspace = Workspace::new();
    let mut action = None;
    drop(workspace.run(&transport).unwrap().project(|accepted| {
        assert_eq!(accepted.output().results().len(), 3);
        for step in accepted.output().results() {
            assert_eq!(step.remote().unwrap().evidence.ac_misses, 1);
        }
        action = Some(
            accepted
                .output()
                .selected()
                .unwrap()
                .remote()
                .unwrap()
                .action_digest
                .clone(),
        );
        TerminalOutput::new(0, String::new(), String::new())
    }));
    let action = action.unwrap();
    for path in cas_fixture::completed_blob_paths(&action) {
        std::fs::remove_file(path).unwrap();
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let cache = runtime.block_on(async {
        let channel = tonic::transport::Endpoint::from_shared(tonic_endpoint(&endpoint).unwrap())
            .unwrap()
            .connect()
            .await
            .unwrap();
        CacheClient::new(channel, String::new(), TransferPolicy::default()).unwrap()
    });
    // Clear the two fixture-store indices and require the absence to be
    // visible independently of the action cache.
    runtime.block_on(async {
        for _ in 0..2 {
            assert!(cache.read_blob_verified(&action, |_| Ok(())).await.is_err());
        }
        let required = BTreeSet::from([action.clone()]);
        assert_eq!(cache.find_missing(&required).await.unwrap(), required);
    });

    drop(workspace.run(&transport).unwrap().project(|accepted| {
        let result = accepted.output().selected().unwrap().remote().unwrap();
        assert_eq!(result.action_digest, action);
        assert_eq!(
            result.result.output_files()[0].digest(),
            &ReapiDigest::of_bytes(b"aaaaaaaaa")
        );
        for step in accepted.output().results() {
            let evidence = &step.remote().unwrap().evidence;
            assert_eq!(evidence.ac_hits, 1);
            assert!(evidence.uploaded_digests.is_empty());
        }
        TerminalOutput::new(0, String::new(), String::new())
    }));
    runtime.block_on(async {
        let required = BTreeSet::from([action]);
        assert_eq!(cache.find_missing(&required).await.unwrap(), required);
    });
    workspace.assert_no_outputs();
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink and fixture CAS paths"]
fn nativelink_chain_reexecutes_only_for_missing_cached_output_bytes() {
    let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    let config = RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap();
    let native = ActionChainReapiTransport::new(config).unwrap();
    let workspace = Workspace::new();
    let output = ReapiDigest::of_bytes(b"aaaaaaaaa");
    let run = |hits: [u64; 3]| {
        let mut action = None;
        drop(workspace.run(&native).unwrap().project(|accepted| {
            let result = accepted.output();
            assert_eq!(result.results().len(), hits.len());
            for (step, hits) in result.results().iter().zip(hits) {
                let evidence = &step.remote().unwrap().evidence;
                assert_eq!(evidence.ac_hits, hits);
                assert_eq!(evidence.ac_misses, 1 - hits);
                assert_eq!(evidence.direct_local_actions, 0);
            }
            let selected = result.selected().unwrap().remote().unwrap();
            assert_eq!(selected.result.output_files()[0].digest(), &output);
            action = Some(selected.action_digest.clone());
            TerminalOutput::new(0, String::new(), String::new())
        }));
        action.unwrap()
    };
    let action = run([0, 0, 0]);
    mutate_completed_blob(&output, CasMutation::Remove);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let channel = tonic::transport::Endpoint::from_shared(tonic_endpoint(&endpoint).unwrap())
            .unwrap()
            .connect()
            .await
            .unwrap();
        let cache = CacheClient::new(channel, String::new(), TransferPolicy::default()).unwrap();
        // Retire both stale fixture-store indices. The exact AC record must
        // still reference the missing bytes before the Build is attempted.
        for _ in 0..2 {
            assert!(cache.read_blob_verified(&output, |_| Ok(())).await.is_err());
        }
        let missing = BTreeSet::from([output.clone()]);
        assert_eq!(cache.find_missing(&missing).await.unwrap(), missing);
        let cached = cache
            .get_action_result(&action, Vec::new())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            cached.output_files[0].digest.as_ref().unwrap(),
            &crate::command::digest_to_proto(&output),
        );
    });

    let source = workspace.root.join("input");
    let before = std::fs::read(&source).unwrap();
    let mut drift = transport(None);
    drift.change_source_after_cache_miss = Some(source.clone());
    let error = workspace.run(&drift).unwrap_err().to_string();
    assert!(error.contains("changed before execution"), "{error}");
    assert_eq!(drift.executions.load(Ordering::SeqCst), 2);
    std::fs::write(source, before).unwrap();

    assert_eq!(run([1, 1, 0]), action);
    assert_eq!(run([1, 1, 1]), action);
    mutate_completed_blob(&output, CasMutation::Corrupt);
    let error = workspace.run(&native).unwrap_err().to_string();
    assert!(error.contains("download digest mismatch:"), "{error}");
    workspace.assert_no_outputs();
}

async fn read_fixture_cas_blob(cache: &CacheClient, digest: &ReapiDigest) -> Vec<u8> {
    const MAX_FIXTURE_BLOB_BYTES: u64 = 64 * 1024;
    assert!(digest.size_bytes() <= MAX_FIXTURE_BLOB_BYTES);
    let size = digest.size_bytes() as usize;
    let mut bytes = Vec::with_capacity(size);
    cache
        .read_blob_verified(digest, |chunk| {
            if chunk.len() > size - bytes.len() {
                return Err(CacheError::Sink(
                    "fixture CAS blob exceeded its digest size".into(),
                ));
            }
            bytes.extend_from_slice(chunk);
            Ok(())
        })
        .await
        .unwrap();
    bytes
}

async fn check_consumer_param_file(
    config: &RemoteConfig,
    action_digest: &ReapiDigest,
    owner: &ConfiguredTargetKey,
) {
    use crate::executor::digest_from_proto;

    let endpoint = tonic_endpoint(config.executor.as_deref().unwrap()).unwrap();
    let channel = tonic::transport::Endpoint::from_shared(endpoint)
        .unwrap()
        .connect()
        .await
        .unwrap();
    let cache = CacheClient::new(
        channel,
        config.instance_name.clone().unwrap_or_default(),
        TransferPolicy::default(),
    )
    .unwrap();
    let done = crate::test_roots::owner_path(owner, "done");
    let input = crate::test_roots::owner_path(owner, "file");
    let param_path = format!("{done}-0.params");
    let expected_bytes = format!("consume\n{input}\n");

    let action = crate::proto::Action::decode(
        read_fixture_cas_blob(&cache, action_digest)
            .await
            .as_slice(),
    )
    .unwrap();
    let command_digest = digest_from_proto(action.command_digest.as_ref().unwrap()).unwrap();
    let command = crate::proto::Command::decode(
        read_fixture_cas_blob(&cache, &command_digest)
            .await
            .as_slice(),
    )
    .unwrap();
    assert_eq!(command.output_files, [done]);
    assert_eq!(command.arguments[1..], [format!("@{param_path}")]);

    let (parent, basename) = param_path.rsplit_once('/').unwrap();
    let mut digest = digest_from_proto(action.input_root_digest.as_ref().unwrap()).unwrap();
    for component in parent.split('/') {
        let directory = crate::proto::Directory::decode(
            read_fixture_cas_blob(&cache, &digest).await.as_slice(),
        )
        .unwrap();
        let mut dirs = directory
            .directories
            .iter()
            .filter(|dir| dir.name == component);
        let child = dirs.next().expect("parameter directory in the input tree");
        assert!(dirs.next().is_none(), "duplicate parameter directory");
        digest = digest_from_proto(child.digest.as_ref().unwrap()).unwrap();
    }
    let directory =
        crate::proto::Directory::decode(read_fixture_cas_blob(&cache, &digest).await.as_slice())
            .unwrap();
    let mut files = directory.files.iter().filter(|file| file.name == basename);
    let file = files.next().expect("parameter file in the input tree");
    assert!(files.next().is_none(), "duplicate parameter file");
    assert!(file.is_executable, "native virtual input mode");
    let digest = digest_from_proto(file.digest.as_ref().unwrap()).unwrap();
    assert_eq!(digest, ReapiDigest::of_bytes(expected_bytes.as_bytes()));
    assert_eq!(
        read_fixture_cas_blob(&cache, &digest).await,
        expected_bytes.as_bytes()
    );
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink"]
fn nativelink_chain_generated_file_tree_cache_change_restore() {
    let workspace = Workspace::new();
    let transport = transport(None);
    let mut original = None;
    for (run, (bytes, hit)) in [
        (b"aaa".as_slice(), false),
        (b"aaa", true),
        (b"bbb", false),
        (b"aaa", true),
    ]
    .into_iter()
    .enumerate()
    {
        std::fs::write(workspace.root.join("input"), bytes).unwrap();
        drop(workspace.run(&transport).unwrap().project(|accepted| {
            let results = accepted
                .output()
                .results()
                .iter()
                .map(|step| step.remote().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(results.len(), 3);
            for (index, result) in results.iter().enumerate() {
                let hit = if index == 0 { run != 0 } else { hit };
                assert_eq!(result.evidence.ac_hits, u64::from(hit));
                assert_eq!(result.evidence.ac_misses, u64::from(!hit));
                assert!(result.output_blobs.is_empty());
                assert!(result.evidence.materialized_outputs.is_empty());
                if hit {
                    assert!(result.evidence.uploaded_digests.is_empty());
                }
            }
            assert_eq!(
                results[0].result.output_files()[0].path(),
                crate::test_roots::owner_path(&workspace.owner, "seed")
            );
            assert_eq!(
                results[0].result.output_files()[0].digest(),
                &ReapiDigest::of_bytes(b"seed")
            );
            let producer = &results[1].result;
            assert_eq!(
                producer.output_files()[0].path(),
                crate::test_roots::owner_path(&workspace.owner, "file")
            );
            assert_eq!(
                producer.output_files()[0].digest(),
                &ReapiDigest::of_bytes(bytes)
            );
            assert!(!producer.output_files()[0].is_executable());
            assert_eq!(producer.output_directories().len(), 2);
            let tree = producer
                .output_directories()
                .iter()
                .find(|tree| tree.path() == crate::test_roots::owner_path(&workspace.owner, "tree"))
                .unwrap();
            assert_eq!(tree.directories(), ["", "empty", "nested"]);
            assert_eq!(tree.files().len(), 1);
            assert_eq!(tree.files()[0].path(), "nested/value");
            assert_eq!(tree.files()[0].digest(), &ReapiDigest::of_bytes(bytes));
            assert!(!tree.files()[0].is_executable());
            let empty = producer
                .output_directories()
                .iter()
                .find(|tree| {
                    tree.path() == crate::test_roots::owner_path(&workspace.owner, "emptytree")
                })
                .unwrap();
            assert_eq!(empty.directories(), [""]);
            assert!(empty.files().is_empty());
            let selected = accepted.output().selected().unwrap().remote().unwrap();
            assert_eq!(selected.action_digest, results[2].action_digest);
            assert_eq!(
                selected.result.output_files()[0].path(),
                crate::test_roots::owner_path(&workspace.owner, "done")
            );
            assert_eq!(
                selected.result.output_files()[0].digest(),
                &ReapiDigest::of_bytes(&bytes.repeat(3))
            );
            assert_eq!(
                selected.result.output_directories()[0].path(),
                crate::test_roots::owner_path(&workspace.owner, "result_tree")
            );
            assert_eq!(selected.result.output_directories()[0].directories(), [""]);
            assert!(selected.result.output_directories()[0].files().is_empty());
            let digests = results
                .iter()
                .map(|result| result.action_digest.clone())
                .collect::<Vec<_>>();
            if let Some(original) = &original {
                assert_eq!(original == &digests, bytes == b"aaa");
            } else {
                original = Some(digests);
            }
            TerminalOutput::new(0, String::new(), String::new())
        }));
        transport.assert_resource_zero();
        workspace.assert_no_outputs();
    }
    assert_eq!(transport.resource_counters.lock().unwrap().len(), 4);
    assert_eq!(transport.executions.load(Ordering::SeqCst), 12);

    let cold = original.unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            check_consumer_param_file(&transport.inner.config, &cold[2], &workspace.owner),
        )
        .await
        .expect("fixture CAS parameter readback timed out");
    });
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink and fixture CAS paths"]
fn nativelink_chain_generated_cas_eviction_and_corruption_block_consumer() {
    let workspace = Workspace::new();
    for (mutation, bytes) in [
        (CasMutation::Remove, b"evicted".as_slice()),
        (CasMutation::Corrupt, b"corrupt"),
    ] {
        std::fs::write(workspace.root.join("input"), bytes).unwrap();
        let transport = transport(Some(mutation));
        let error = workspace.run(&transport).unwrap_err().to_string();
        let expected = match mutation {
            CasMutation::Remove => "REAPI CAS is missing input",
            CasMutation::Corrupt => "download digest mismatch:",
        };
        assert!(error.contains(expected), "{error}");
        assert_eq!(
            transport.executions.load(Ordering::SeqCst),
            2,
            "consumer Execute must not start"
        );
        workspace.assert_no_outputs();
    }
    // Distinct public tool sources ensure these cannot reuse a valid producer AC result.
    for (exit, expected) in [(7, "exited 7"), (0, "output")] {
        let workspace = Workspace::new();
        std::fs::write(workspace.root.join("input"), b"producer-rejection").unwrap();
        std::fs::write(
            workspace.root.join("tools/tool"),
            TOOL.replace(
                "if [ \"$1\" = produce ]; then",
                &format!("if [ \"$1\" = produce ]; then\n  exit {exit}"),
            ),
        )
        .unwrap();
        let transport = transport(None);
        let error = workspace.run(&transport).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert_eq!(transport.executions.load(Ordering::SeqCst), 2);
        workspace.assert_no_outputs();
    }
}

#[derive(Debug)]
struct CancelledChainArgs;
impl slug_build_api_v2::ArgsDirectoryContext for CancelledChainArgs {
    fn is_cancelled(&self) -> bool {
        true
    }
    fn list(
        &self,
        _: &slug_build_api_v2::AnalysisArtifact,
    ) -> Result<Vec<slug_build_api_v2::AnalysisArtifact>, slug_build_api_v2::ArgsExpansionError>
    {
        panic!("cancelled chain must not discover directories")
    }
}

#[test]
fn chain_start_uses_current_consumer_cancellation_before_connection() {
    let workspace = Workspace::new();
    std::fs::write(
        workspace.root.join("defs.bzl"),
        format!(
            "def _map(value):\n    return value\n{}",
            DEFS.replace(
                "    args.add('consume')",
                "    args.add_all(['consume'], map_each = _map)"
            ),
        ),
    )
    .unwrap();
    let inputs = workspace.prepare();
    let transport = ActionChainReapiTransport::new(
        RemoteConfig::from_args(&["--remote_executor=grpc://127.0.0.1:1"]).unwrap(),
    )
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let error = match runtime.block_on(transport.start(inputs.clone(), &CancelledChainArgs)) {
        Err(error) => error,
        Ok(_) => panic!("cancelled chain must not create a session"),
    };
    assert!(
        error.to_string().contains("Args expansion cancelled"),
        "{error}"
    );
    assert_eq!(
        Template::prepare(
            &inputs,
            &Default::default(),
            &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
            None,
        )
        .unwrap()
        .len(),
        3
    );
}

#[path = "../../../slug_core_v2/src/runtime/source_staging/resource_set_test_support.rs"]
mod resource_support;
#[test]
fn resource_chain_preflight_retains_failing_original_without_invoking_it() {
    let workspace = Workspace::new();
    let original = workspace.prepare();
    let (inputs, counter) = original.with_resource_set_invocation_counter().unwrap();
    assert_eq!(inputs.metadata(), original.metadata());
    let plan = inputs.plan().unwrap();
    let mut resources = 0;
    for action in plan.actions() {
        if let Some(spawn) = action.action().spawn_spec() {
            let resource = spawn
                .resource_set()
                .expect("actual original chain resource");
            assert!(resource.published_callable().original_slot().is_some());
            let error = resource
                .evaluate(
                    slug_build_api_v2::actions::ResourceSetInputs {
                        os: slug_build_api_v2::actions::ResourceSetOs::Linux,
                        parent_input_count: 2,
                    },
                    &resource_support::Context::default(),
                )
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("real-chain-resource-must-not-execute"),
                "{error}"
            );
            resources += 1;
        }
    }
    assert_eq!(resources, 2);
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    counter.store(0, Ordering::SeqCst);
    // The same source/chain projection owner receives both resource-bearing
    // Spawns, whose errors cannot be invoked to decide remote support.
    let templates = Template::prepare(
        &inputs,
        &Default::default(),
        &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
        None,
    )
    .unwrap();
    assert_eq!(templates.len(), 3);
    assert_eq!(counter.load(Ordering::SeqCst), 0);
    // The closed helper refuses instead of inventing a callback for a plain plan.
    std::fs::write(
        workspace.root.join("defs.bzl"),
        DEFS.replace("resource_set=_resources, ", ""),
    )
    .unwrap();
    assert!(
        workspace
            .prepare()
            .with_resource_set_invocation_counter()
            .is_err()
    );
}
