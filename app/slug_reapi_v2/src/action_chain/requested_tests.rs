use slug_core_v2::runtime::BzlmodCommandPolicyKey;
use slug_core_v2::runtime::BzlmodEnvironmentPolicyKey;
use slug_core_v2::runtime::LockfileMode;
use slug_core_v2::runtime::TargetPattern;
use slug_core_v2::runtime::TerminalOutput;

use super::tests::Workspace;
use super::*;

const DEFS: &str = r#"def _impl(ctx):
    out = ctx.actions.declare_file(ctx.label.name + '.out')
    unused = ctx.actions.declare_file(ctx.label.name + '.unused')
    ctx.actions.write(unused, 'unselected')
    if ctx.attr.dep:
        ctx.actions.run(executable=ctx.attr.tool[DefaultInfo].files.to_list()[0], inputs=ctx.attr.dep[DefaultInfo].files, outputs=[out], arguments=['consume'])
    else:
        ctx.actions.write(out, 'shared')
    return [DefaultInfo(files=depset([out]))]
stage = rule(implementation=_impl, attrs={'dep':attr.label(), 'tool':attr.label(allow_single_file=True)})
"#;

pub(super) fn workspace() -> Workspace {
    let workspace = Workspace::new();
    std::fs::write(workspace.root.join("defs.bzl"), DEFS).unwrap();
    std::fs::write(
        workspace.root.join("BUILD.bazel"),
        "load(':defs.bzl', 'stage')\nplatform(name='platform')\nexports_files(['tools/tool', 'input'])\nstage(name='seed', tool='tools/tool')\nstage(name='one', dep=':seed', tool='tools/tool')\nstage(name='two', dep=':seed', tool='tools/tool')\n",
    )
    .unwrap();
    workspace
}

pub(super) fn prepare(
    workspace: &Workspace,
    targets: &[&str],
) -> slug_core_v2::runtime::NativeActionChainInputs {
    let targets = targets
        .iter()
        .map(|target| TargetPattern::parse(target).unwrap())
        .collect::<Vec<_>>();
    let accepted = workspace
        .runtime
        .prepare_native_requested_action_inputs_with_repository_environment(
            &targets,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[format!(
                "file://{}/empty-registry",
                workspace.root.display()
            )],
            Default::default(),
            Default::default(),
        )
        .unwrap();
    let mut inputs = None;
    drop(accepted.project(|value| {
        inputs = Some(value.clone());
        TerminalOutput::new(0, String::new(), String::new())
    }));
    inputs.unwrap()
}

fn transport() -> ActionChainReapiTransport {
    ActionChainReapiTransport::new(
        RemoteConfig::from_args(&["--remote_executor=grpc://127.0.0.1:1"]).unwrap(),
    )
    .unwrap()
}

pub(super) fn disconnected_session(
    inputs: slug_core_v2::runtime::NativeActionChainInputs,
) -> ActionChainReapiSession {
    let transport = transport();
    let channel = tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy();
    ActionChainReapiSession {
        readback_probe: None,
        templates: Template::prepare(
            &inputs,
            &Default::default(),
            &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
            None,
        )
        .unwrap(),
        inputs,
        config: transport.config,
        results: Vec::new(),
        cache: Arc::new(
            CacheClient::new(channel.clone(), String::new(), TransferPolicy::default()).unwrap(),
        ),
        channel,
        identity: Arc::new(()),
    }
}

#[test]
fn requested_templates_bind_shared_producer_and_keep_all_root_results() {
    let workspace = workspace();
    let inputs = prepare(&workspace, &["//:one", "//:two", "//:input", "//:one"]);
    let plan = inputs.plan().unwrap();
    assert!(plan.selected_action().is_none());
    let requested = plan.requested().unwrap();
    assert_eq!(requested.selection().targets().len(), 4);
    assert_eq!(requested.artifact_producers(), [Some(1), Some(2), None]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let mut session = disconnected_session(inputs.clone());
    assert_eq!(
        session.templates.len(),
        3,
        "shared producer once; unrelated writes excluded"
    );
    let digest = ReapiDigest::of_bytes(b"verified shared output");
    for (index, step) in plan.actions().iter().enumerate() {
        if index > 0 {
            assert!(session.templates[index].bind(&[]).is_err());
        }
        let bound = session.templates[index].bind(&session.results).unwrap();
        if index > 0 {
            let shared = bound
                .tree
                .entries()
                .iter()
                .find(|entry| {
                    entry.path() == crate::test_roots::owner_path(&workspace.owner, "seed.out")
                })
                .unwrap();
            assert_eq!(shared.digest(), &digest);
            assert!(shared.is_executable());
            assert_eq!(bound.generated, BTreeSet::from([digest.clone()]));
        }
        session
            .results
            .push(ActionChainStepResult::Remote(RemoteExecutionResult {
                action_digest: ReapiDigest::of_bytes(&[index as u8]),
                platform_properties: Default::default(),
                result: ActionResult::new(
                    step.action()
                        .outputs()
                        .iter()
                        .map(|output| GeneratedOutput::new(output.path(), digest.clone(), false))
                        .collect(),
                ),
                output_blobs: Default::default(),
                evidence: ExecutionEvidence::reapi("synthetic verified metadata"),
            }));
    }
    let result = runtime.block_on(transport().finish(session)).unwrap();
    assert!(result.selected().is_none());
    assert_eq!(result.results().len(), 3);
    for (artifact, producer) in requested
        .selection()
        .artifacts()
        .iter()
        .zip(requested.artifact_producers())
    {
        if let Some(producer) = producer {
            assert_eq!(
                result.results()[*producer]
                    .remote()
                    .unwrap()
                    .result
                    .output_files()[0]
                    .path(),
                artifact.path()
            );
        } else {
            assert!(matches!(artifact, AnalysisArtifact::Source(_)));
        }
    }
}

#[test]
fn requested_later_policy_failure_precedes_connection() {
    let workspace = workspace();
    std::fs::write(workspace.root.join("defs.bzl"), DEFS.replace(
        "arguments=['consume']",
        "arguments=['consume'], execution_requirements={'no-remote':'1'} if ctx.label.name == 'two' else {}",
    )).unwrap();
    let inputs = prepare(&workspace, &["//:one", "//:two"]);
    assert_eq!(inputs.plan().unwrap().actions().len(), 3);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let error = match runtime.block_on(transport().start(
        inputs,
        &slug_build_api_v2::UnsupportedTreeArgsDirectoryContext,
    )) {
        Ok(_) => panic!("unsupported later root started a session"),
        Err(error) => error,
    };
    assert!(matches!(error, RemoteExecutionError::Command(_)), "{error}");
    assert!(
        error.to_string().contains("execution requirements"),
        "{error}"
    );
}

#[test]
fn requested_source_only_does_not_connect_real_reapi_transport() {
    let workspace = workspace();
    let accepted = workspace
        .runtime
        .execute_requested_actions_with_repository_environment(
            &[TargetPattern::parse("//:input").unwrap()],
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[format!(
                "file://{}/empty-registry",
                workspace.root.display()
            )],
            Default::default(),
            Default::default(),
            &transport(),
        )
        .unwrap();
    drop(accepted.project(|result| {
        let result = result.as_ref().expect("source-only build succeeds");
        assert!(result.output().is_none());
        let plan = result.inputs().plan().unwrap();
        assert!(plan.actions().is_empty());
        assert_eq!(plan.requested().unwrap().artifact_producers(), [None]);
        assert_eq!(result.inputs().sources().len(), 1);
        TerminalOutput::new(0, String::new(), String::new())
    }));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod executable_custody {
    use std::fs;
    use std::io;
    use std::net::SocketAddr;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;
    use std::process::Stdio;
    use std::sync::OnceLock;

    use slug_core_v2::runtime::ActionChainOutputTransport;
    use slug_core_v2::runtime::PlannedActionOutputStaging;
    use slug_core_v2::runtime::ProcessHostOwner;
    use slug_core_v2::runtime::WorkspaceRuntime;
    use slug_reapi_cache_v2::digest::ReapiDigestWriter;

    use super::super::tests::fixture;
    use super::*;

    // Only this fixture adds a local child. It never changes the requested
    // action, the staged payload or the result from the real transport.
    struct Transport {
        inner: ActionChainReapiTransport,
        cargo: Option<PathBuf>,
        prepared: OnceLock<[ReapiDigest; 3]>,
    }

    impl ActionChainTransport for Transport {
        type Session = ActionChainReapiSession;
        type Staged = StagedChainAction;
        type Output = ActionChainRemoteResult;
        type Error = RemoteExecutionError;

        async fn start(
            &self,
            inputs: NativeActionChainInputs,
            args: &dyn slug_build_api_v2::ArgsDirectoryContext,
        ) -> Result<Self::Session, Self::Error> {
            let plan = inputs.plan().unwrap();
            assert!(plan.requested().is_some());
            let [step] = plan.actions() else {
                panic!("fixture requires one real remote action");
            };
            assert!(step.action().spawn_spec().is_some());
            let [input] = step.inputs() else {
                panic!("fixture requires one declared source");
            };
            assert!(matches!(
                input.artifact(),
                AnalysisArtifact::Source(label) if label.target().as_str() == "input.txt"
            ));
            assert!(input.producer().is_none());
            self.inner.start(inputs, args).await
        }

        async fn stage(
            &self,
            session: &mut Self::Session,
            index: usize,
        ) -> Result<Self::Staged, Self::Error> {
            self.inner.stage(session, index).await
        }

        async fn stage_for_execution(
            &self,
            session: &mut Self::Session,
            index: usize,
        ) -> Result<ActionChainStage<Self::Staged>, Self::Error> {
            self.inner.stage_for_execution(session, index).await
        }

        async fn probe_action_cache(
            &self,
            session: &mut Self::Session,
            index: usize,
            staged: Self::Staged,
        ) -> Result<ActionChainCacheProbe<Self::Staged>, Self::Error> {
            let probe = self.inner.probe_action_cache(session, index, staged).await?;
            assert!(matches!(&probe, ActionChainCacheProbe::Miss(_)));
            Ok(probe)
        }

        async fn execute(
            &self,
            session: &mut Self::Session,
            index: usize,
            staged: Self::Staged,
        ) -> Result<(), Self::Error> {
            self.inner.execute(session, index, staged).await
        }

        async fn execute_requested(
            &self,
            session: &mut Self::Session,
            index: usize,
            staged: Self::Staged,
        ) -> Result<Option<CompletedActionFailure>, Self::Error> {
            assert_eq!(index, 0);
            let StagedPayload::Remote {
                identity,
                uploaded,
                action_cache: Some(ActionCacheLookup::Miss),
                ..
            } = &staged.payload
            else {
                panic!("fixture requires the cold remote action with staged inputs");
            };
            assert!(uploaded.contains(&ReapiDigest::of_bytes(b"prepared-proof\n")));
            self.prepared
                .set([
                    identity.action_digest.clone(),
                    identity.command_digest.clone(),
                    identity.input_root_digest.clone(),
                ])
                .expect("exactly one prepared execution");
            if let Some(cargo) = &self.cargo {
                let status = Command::new("/bin/sh")
                    .args([
                        "-c",
                        "\"$1\" --version; status=$?; exit \"$status\"",
                        "fixture",
                    ])
                    .arg(cargo)
                    .env_clear()
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .unwrap();
                assert!(status.success(), "test-only local child failed: {status}");
            }
            self.inner.execute_requested(session, index, staged).await
        }

        async fn finish(&self, session: Self::Session) -> Result<Self::Output, Self::Error> {
            self.inner.finish(session).await
        }
    }

    impl ActionChainOutputTransport for Transport {
        async fn stage_outputs(
            &self,
            session: &mut Self::Session,
            staging: &[PlannedActionOutputStaging],
        ) -> Result<(), Self::Error> {
            self.inner.stage_outputs(session, staging).await
        }
    }

    #[test]
    #[ignore = "requires private supervised scratch, pinned executable, and fresh loopback NativeLink"]
    fn prepared_build_observes_undeclared_cargo_exec() {
        let scratch = PathBuf::from(std::env::var_os("TEST_TMPDIR").unwrap());
        let workspace = std::env::current_dir().unwrap();
        assert_eq!(workspace, scratch.join("workspace"));
        assert!(fs::read_dir(&workspace).unwrap().next().is_none());

        let cargo = scratch.join("operand");
        let expected =
            ReapiDigest::parse(&std::env::var("SLUG_V2_PREPARED_CARGO_DIGEST").unwrap()).unwrap();
        assert!((64..=64 << 20).contains(&expected.size_bytes()));
        let mut image = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&cargo)
            .unwrap();
        assert!(image.metadata().unwrap().is_file());
        let mut digest = ReapiDigestWriter::new(expected.size_bytes());
        io::copy(&mut image, &mut digest).unwrap();
        assert_eq!(digest.finish(), expected);
        assert_eq!(
            image.metadata().unwrap().permissions().mode() & 0o777,
            0o555
        );

        let registry = fixture::write_local_module(
            &workspace,
            "module(name='stage')\nregister_execution_platforms('//:platform')\n",
        );
        fs::write(
            workspace.join("defs.bzl"),
            r#"def _impl(ctx):
    out = ctx.actions.declare_file("proof.out")
    src = ctx.file.input
    ctx.actions.run_shell(
        inputs = [src],
        outputs = [out],
        command = "IFS= read -r line < \"$1\" && printf '%s' \"$line\" > \"$2\"",
        arguments = [src.path, out.path],
    )
    return [DefaultInfo(files = depset([out]))]
stage = rule(implementation = _impl, attrs = {"input": attr.label(allow_single_file = True, mandatory = True)})
"#,
        )
        .unwrap();
        fs::write(
            workspace.join("BUILD.bazel"),
            "load(':defs.bzl', 'stage')\nplatform(name='platform')\nexports_files(['input.txt'])\nstage(name='one', input='input.txt')\n",
        )
        .unwrap();
        fs::write(workspace.join("input.txt"), b"prepared-proof\n").unwrap();

        let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
        let address: SocketAddr = endpoint.strip_prefix("grpc://").unwrap().parse().unwrap();
        assert!(address.ip().is_loopback() && address.port() != 0);
        let config = RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap();
        let transport = Transport {
            inner: ActionChainReapiTransport::new(config).unwrap(),
            cargo: match std::env::var("SLUG_V2_PREPARED_CARGO_INJECT").unwrap().as_str() {
                "0" => None,
                "1" => Some(cargo),
                _ => panic!("fixture injection must be zero or one"),
            },
            prepared: OnceLock::new(),
        };
        let runtime = WorkspaceRuntime::new(&workspace, ProcessHostOwner::native()).unwrap();
        let accepted = runtime
            .execute_and_publish_requested_actions_with_repository_environment(
                &[TargetPattern::parse("//:one").unwrap()],
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Off,
                &[registry],
                Default::default(),
                Default::default(),
                &transport,
            )
            .unwrap()
            .project(|result| {
                let result = result.as_ref().unwrap();
                let receipt =
                    crate::requested_build_success_json(result, "one-shot", None).unwrap();
                TerminalOutput::new(0, String::new(), receipt)
            })
            .publish();
        let (_, code, _, receipt) = accepted.into_parts();
        assert_eq!(code, 0);
        let [action, command, input_root] = transport.prepared.get().unwrap();
        println!("PREPARED_REQUEST {action} {command} {input_root}");
        println!(
            "PREPARED_BUILD {}",
            std::str::from_utf8(&receipt).unwrap().trim_end()
        );
    }
}
