//! Read the selected public Rustc virtual input from a live bootstrap store.

use slug_build_api_v2::actions::ForcedMultilineParamCommitment;
use slug_reapi_cache_v2::proto::Command;
use slug_reapi_cache_v2::proto::Digest;
use slug_reapi_cache_v2::proto::Directory;

use super::*;

const MAX_METADATA: u64 = 4 << 20;
const MAX_PARAMETER: u64 = 4 << 20;
const MAX_LINES: usize = 65_536;

fn parameter_path(primary: &str) -> WitnessResult<String> {
    let parts: Vec<_> = primary.splitn(8, '/').collect();
    if let ["bazel-out", config, "bin", "app", "slug_cli_v2", "slug"] = parts.as_slice()
        && !config.is_empty()
        && config.len() <= 1024
        && !matches!(*config, "." | "..")
        && config
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    {
        return Ok(format!("{primary}-0.params"));
    }
    Err("invalid bootstrap Rustc primary output path".into())
}

fn bind_parameter(command: &Command, primary: &str, path: &str) -> WitnessResult<usize> {
    if !command.working_directory.is_empty()
        || command
            .output_paths
            .iter()
            .filter(|path| path.as_str() == primary)
            .count()
            != 1
        || command
            .output_paths
            .iter()
            .filter(|path| path.ends_with("/bin/app/slug_cli_v2/slug"))
            .count()
            != 1
        || command
            .output_files
            .iter()
            .filter(|path| path.as_str() == primary)
            .count()
            != 1
        || command
            .output_directories
            .iter()
            .any(|path| path == primary)
    {
        return Err("Rustc Command does not declare the exact selected primary File".into());
    }
    let expected = format!("@{path}");
    let mut matches = command
        .arguments
        .iter()
        .enumerate()
        .filter(|(_, arg)| *arg == &expected);
    let ordinal = matches
        .next()
        .ok_or("Rustc Command has no selected parameter argument")?
        .0;
    if matches.next().is_some() {
        return Err("Rustc Command repeats the selected parameter argument".into());
    }
    Ok(ordinal)
}

fn digest(raw: Option<&Digest>) -> WitnessResult<ReapiDigest> {
    Ok(from_proto(raw.ok_or("missing Rustc witness CAS digest")?)?)
}

fn child(directory: &Directory, name: &str, leaf: bool) -> WitnessResult<ReapiDigest> {
    let mut files = directory.files.iter().filter(|file| file.name == name);
    let mut dirs = directory.directories.iter().filter(|dir| dir.name == name);
    let (file, dir) = (files.next(), dirs.next());
    if files.next().is_some()
        || dirs.next().is_some()
        || directory.symlinks.iter().any(|link| link.name == name)
    {
        return Err("ambiguous or symlinked Rustc parameter path".into());
    }
    match (leaf, file, dir) {
        (false, None, Some(dir)) => digest(dir.digest.as_ref()),
        (true, Some(file), None) if file.is_executable => digest(file.digest.as_ref()),
        _ => Err("Rustc parameter path has a missing or wrong-kind entry".into()),
    }
}

async fn read(
    client: &CacheClient,
    digest: &ReapiDigest,
    remaining: &mut u64,
) -> WitnessResult<Vec<u8>> {
    let size = digest.size_bytes();
    *remaining = remaining
        .checked_sub(size)
        .ok_or("Rustc CAS read exceeds its byte budget")?;
    let mut bytes = Vec::with_capacity(size as usize);
    client
        .read_blob_verified(digest, |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        })
        .await?;
    Ok(bytes)
}

async fn observe(
    endpoint: Endpoint,
    action: &ReapiDigest,
    primary: &str,
    path: &str,
) -> WitnessResult<serde_json::Value> {
    let client = CacheClient::new(
        endpoint.connect().await?,
        String::new(),
        TransferPolicy::default(),
    )?;
    let mut metadata = MAX_METADATA;
    let action_body = Action::decode(read(&client, action, &mut metadata).await?.as_slice())?;
    let command = digest(action_body.command_digest.as_ref())?;
    let command_body = Command::decode(read(&client, &command, &mut metadata).await?.as_slice())?;
    let argument = bind_parameter(&command_body, primary, path)?;
    let argv_sha256 = ForcedMultilineParamCommitment::argv_sha256(
        command_body.arguments.iter().map(String::as_str),
    );
    let root = digest(action_body.input_root_digest.as_ref())?;
    let mut payload = root.clone();
    let mut parts = path.split('/').peekable();
    while let Some(name) = parts.next() {
        let directory =
            Directory::decode(read(&client, &payload, &mut metadata).await?.as_slice())?;
        payload = child(&directory, name, parts.peek().is_none())?;
    }
    let mut remaining = MAX_PARAMETER;
    let bytes = read(&client, &payload, &mut remaining).await?;
    if !bytes.ends_with(b"\n") {
        return Err("Rustc multiline parameter file is missing terminal LF".into());
    }
    let lines = bytes.iter().filter(|byte| **byte == b'\n').count();
    if lines > MAX_LINES {
        return Err("Rustc parameter file exceeds its line limit".into());
    }
    let mut receipt = serde_json::json!({
        "action": action.to_string(), "command": command.to_string(), "input_root": root.to_string(),
        "primary": primary, "argument": argument, "path": path, "is_executable": true,
        "digest": payload.to_string(), "lines": lines,
    });
    if let Some(sha256) = argv_sha256 {
        receipt["argv_sha256"] = serde_json::Value::String(sha256);
    }
    Ok(receipt)
}

#[test]
#[ignore = "requires the selected public Rustc Action and its live supervised local NativeLink CAS"]
fn nativelink_bootstrap_rustc_parameter_witness() -> WitnessResult<()> {
    let requested = std::env::var("SLUG_V2_BOOTSTRAP_RUSTC_ACTION")?;
    let actions = parse_request(&requested)?;
    let [action] = actions.as_slice() else {
        return Err("Rustc parameter witness requires one Action".into());
    };
    let primary = std::env::var("SLUG_V2_BOOTSTRAP_RUSTC_PRIMARY")?;
    let path = parameter_path(&primary)?;
    let endpoint = loopback_endpoint(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")?)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let receipt = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(20),
            observe(endpoint, action, &primary, &path),
        )
        .await?
    })?;
    println!("\nslug_rustc_parameter={receipt}");
    Ok(())
}

#[test]
fn rustc_parameter_witness_binds_the_primary_and_exact_file() -> WitnessResult<()> {
    use slug_reapi_cache_v2::cache_client::to_proto;
    use slug_reapi_cache_v2::proto::FileNode;
    use slug_reapi_cache_v2::proto::SymlinkNode;

    let primary = "bazel-out/opt/bin/app/slug_cli_v2/slug";
    let path = parameter_path(primary)?;
    assert!(parameter_path("/app/slug_cli_v2/slug").is_err());
    assert!(parameter_path("bazel-out/../bin/app/slug_cli_v2/slug").is_err());
    let mut command = Command {
        arguments: vec!["wrapper".into(), format!("@{path}")],
        output_paths: vec![primary.into()],
        output_files: vec![primary.into()],
        ..Default::default()
    };
    assert_eq!(bind_parameter(&command, primary, &path)?, 1);
    command.arguments.push(format!("@{path}"));
    assert!(bind_parameter(&command, primary, &path).is_err());
    command.arguments.pop();
    command.output_directories.push(primary.into());
    assert!(bind_parameter(&command, primary, &path).is_err());

    let payload = ReapiDigest::of_bytes(b"one\ntwo\n");
    let mut directory = Directory {
        files: vec![FileNode {
            name: "slug-0.params".into(),
            digest: Some(to_proto(&payload)),
            is_executable: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(child(&directory, "slug-0.params", true)?, payload);
    directory.files[0].is_executable = false;
    assert!(child(&directory, "slug-0.params", true).is_err());
    directory.files[0].is_executable = true;
    directory.symlinks.push(SymlinkNode {
        name: "slug-0.params".into(),
        ..Default::default()
    });
    assert!(child(&directory, "slug-0.params", true).is_err());
    Ok(())
}

#[test]
#[ignore = "requires a live supervised local NativeLink CAS"]
fn nativelink_bootstrap_rustc_parameter_witness_roundtrip() -> WitnessResult<()> {
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::ArtifactInputs;
    use slug_build_api_v2::RetainedArgCall;
    use slug_build_api_v2::RetainedArgsRecipe;
    use slug_build_api_v2::RetainedCommandLine;
    use slug_build_api_v2::RetainedCommandLineSegment;
    use slug_build_api_v2::RetainedParamFileFormat;
    use slug_build_api_v2::RetainedScalarArg;
    use slug_build_api_v2::RetainedScalarValue;
    use slug_build_api_v2::RetainedSpawnArgsSnapshot;
    use slug_build_api_v2::RetainedSpawnInvocation;
    use slug_build_api_v2::RetainedSpawnParamFilePolicy;
    use slug_build_api_v2::SpawnExecutable;
    use slug_build_api_v2::SpawnSpec;
    use slug_build_api_v2::UnsupportedTreeArgsDirectoryContext;
    use slug_configuration_v2::NormalizedBazelPath;
    use slug_configuration_v2::native::host::HostPathFlavor;

    use crate::InputTreeEntryKind;
    use crate::ReapiActionIdentity;
    use crate::ReapiCommand;
    use crate::ReapiInputTree;

    let endpoint = loopback_endpoint(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")?)?;
    let output = ActionOutput::new(
        crate::test_roots::root(),
        "app/slug_cli_v2/slug",
        ActionOutputKind::File,
    );
    let primary = output.path();
    let path = parameter_path(primary)?;
    let calls = ["--cfg=one", "--cfg=one", "--remap-path-prefix=${pwd}=."]
        .into_iter()
        .map(|word| {
            RetainedArgCall::Scalar(RetainedScalarArg::new(
                None::<&str>,
                RetainedScalarValue::String(word.into()),
                None::<&str>,
            ))
        })
        .collect::<Vec<_>>();
    let spawn = SpawnSpec::new(
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(NormalizedBazelPath::new(
            HostPathFlavor::Unix,
            "process_wrapper",
        )?)),
        RetainedCommandLine::new(vec![
            RetainedCommandLineSegment::LiteralRun(vec!["--".into(), "rustc".into()].into()),
            RetainedCommandLineSegment::ArgsSnapshot(RetainedSpawnArgsSnapshot::new(
                RetainedArgsRecipe::new(calls, RetainedParamFileFormat::Multiline),
                Some(RetainedSpawnParamFilePolicy::new("@%s", true)),
            )),
        ]),
        ArtifactInputs::new(Vec::new()),
        ArtifactInputs::new(Vec::new()),
        vec![output.clone()],
        None,
        Default::default(),
        Default::default(),
        "Rustc",
        None::<&str>,
    );
    let threshold = output.root().configuration().min_param_file_size()?;
    let expanded =
        spawn.expand_param_files_with_context(&UnsupportedTreeArgsDirectoryContext, threshold)?;
    let mut ends = Vec::new();
    let mut unspilled = spawn
        .render_argv_with_context_and_segment_ends(&UnsupportedTreeArgsDirectoryContext, |end| {
            ends.push(end)
        })?;
    let expected = spawn
        .observe_forced_multiline_param(&unspilled, &ends)
        .ok_or("missing forced multiline Aquery projection")?;
    let [virtual_file] = expanded.param_files() else {
        return Err("expected one actual virtual parameter File".into());
    };
    assert_eq!(expected.path, virtual_file.path());
    assert_eq!(
        expected.digest,
        ReapiDigest::of_bytes(virtual_file.bytes()).to_string()
    );
    assert_eq!(
        expected.argv_sha256,
        ForcedMultilineParamCommitment::argv_sha256(expanded.argv().iter().map(String::as_str),)
            .unwrap()
    );
    let mut moved = ends.clone();
    moved[1] -= 1;
    let moved = spawn
        .observe_forced_multiline_param(&unspilled, &moved)
        .unwrap();
    assert_ne!(moved.argument, expected.argument);
    assert_ne!(moved.argv_sha256, expected.argv_sha256);
    unspilled[expected.argument] = "--cfg=two".to_owned();
    let changed = spawn
        .observe_forced_multiline_param(&unspilled, &ends)
        .unwrap();
    assert_eq!(changed.argv_sha256, expected.argv_sha256);
    assert_ne!(changed.digest, expected.digest);
    let tree = ReapiInputTree::from_entries_and_directories([], [])?
        .with_spawn_param_files_executable(&expanded, true)?;
    let [parameter] = tree.entries() else {
        return Err("expected one expansion-owned parameter File".into());
    };
    let [payload] = tree.inline_blobs() else {
        return Err("expected one expansion-owned parameter blob".into());
    };
    assert_eq!(parameter.path(), path);
    assert_eq!(parameter.kind(), InputTreeEntryKind::ParamFile);
    assert!(parameter.is_executable());
    assert_eq!(parameter.digest(), payload.digest());
    assert_eq!(
        payload.data(),
        b"--cfg=one\n--cfg=one\n--remap-path-prefix=${pwd}=.\n"
    );
    let command = ReapiCommand {
        argv: expanded.argv().to_vec(),
        env: Default::default(),
        output_files: vec![primary.into()],
        output_directories: Vec::new(),
        platform_properties: Default::default(),
    };
    let identity = ReapiActionIdentity::new(&command, tree.root_digest().clone(), None);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            let client = CacheClient::new(
                endpoint.connect().await?,
                String::new(),
                TransferPolicy::default(),
            )?;
            for blob in std::iter::once(payload).chain(tree.directory_blobs()) {
                client
                    .upload_reader_verified(blob.digest(), blob.data())
                    .await?;
            }
            let command_bytes = command.serialized();
            client
                .upload_reader_verified(&identity.command_digest, command_bytes.as_slice())
                .await?;
            client
                .upload_reader_verified(&identity.action_digest, identity.action_bytes())
                .await?;

            let receipt =
                observe(endpoint.clone(), &identity.action_digest, primary, &path).await?;
            assert_eq!(receipt["action"], identity.action_digest.to_string());
            assert_eq!(receipt["command"], identity.command_digest.to_string());
            assert_eq!(receipt["input_root"], tree.root_digest().to_string());
            assert_eq!(receipt["primary"], primary);
            assert_eq!(receipt["argument"], 3);
            assert_eq!(receipt["path"], path);
            assert_eq!(receipt["is_executable"], true);
            assert_eq!(receipt["digest"], payload.digest().to_string());
            assert_eq!(receipt["lines"], 3);
            assert_eq!(receipt["argv_sha256"], expected.argv_sha256);

            let wrong = "bazel-out/native-control-other/bin/app/slug_cli_v2/slug";
            let wrong_path = parameter_path(wrong)?;
            let error = observe(endpoint, &identity.action_digest, wrong, &wrong_path)
                .await
                .expect_err("a different configuration path must not bind the same Action");
            assert_eq!(
                error.to_string(),
                "Rustc Command does not declare the exact selected primary File"
            );

            let mut insufficient = payload.digest().size_bytes() - 1;
            let error = read(&client, payload.digest(), &mut insufficient)
                .await
                .expect_err("the live parameter file must respect the byte budget");
            assert_eq!(error.to_string(), "Rustc CAS read exceeds its byte budget");
            assert_eq!(insufficient, payload.digest().size_bytes() - 1);
            Ok(())
        })
        .await?
    })
}
