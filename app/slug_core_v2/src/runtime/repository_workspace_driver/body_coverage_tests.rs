//! A complete original repository command at a scaled native admission boundary.
//! This is a retained-credit discriminator, never a whole-command RSS bound.
use sha2::Digest as _;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceResult;

use super::*;

const BODY_BYTES: usize = 48 * 1024 * 1024;
const BANK_BYTES: usize = 64 * 1024 * 1024;

struct FixtureBytes {
    state: u64,
    position: usize,
    samples: [u8; 3],
    change_middle: bool,
}
impl FixtureBytes {
    fn new(change_middle: bool) -> Self {
        Self {
            state: 0x9e3779b97f4a7c15,
            position: 0,
            samples: [0; 3],
            change_middle,
        }
    }
}
impl std::io::Read for FixtureBytes {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        let count = output.len().min(BODY_BYTES - self.position);
        for byte in &mut output[..count] {
            self.state ^= self.state << 13;
            self.state ^= self.state >> 7;
            self.state ^= self.state << 17;
            *byte = (self.state >> 24) as u8;
            if self.change_middle && self.position == BODY_BYTES / 2 {
                *byte ^= 1;
            }
            for (slot, position) in [0, BODY_BYTES / 2, BODY_BYTES - 1].into_iter().enumerate() {
                if self.position == position {
                    self.samples[slot] = *byte;
                }
            }
            self.position += 1;
        }
        Ok(count)
    }
}
fn archive(path: &std::path::Path, change_middle: bool) -> ([u8; 32], [u8; 3]) {
    use std::io::Read;
    use std::io::Write;
    let output = std::fs::File::create(path).unwrap();
    let mut tar = tar::Builder::new(
        flate2::GzBuilder::new()
            .mtime(0)
            .write(output, flate2::Compression::fast()),
    );
    let mut header = tar::Header::new_gnu();
    header.set_size(BODY_BYTES as u64);
    header.set_mode(0o644);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_cksum();
    let mut payload = FixtureBytes::new(change_middle);
    // Stream incompressible input; neither the raw nor compressed full file
    // needs a producer Vec outside the actual archive capture owner.
    tar.append_data(&mut header, "large", &mut payload).unwrap();
    assert_eq!(payload.position, BODY_BYTES);
    let mut header = tar::Header::new_gnu();
    let small = b"actual small body\n";
    header.set_size(small.len() as u64);
    header.set_mode(0o644);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_cksum();
    tar.append_data(&mut header, "small", small.as_slice())
        .unwrap();
    tar.into_inner().unwrap().finish().unwrap().flush().unwrap();
    let mut input = std::fs::File::open(path).unwrap();
    let mut digest = sha2::Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = input.read(&mut buffer).unwrap();
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    (digest.finalize().into(), payload.samples)
}

#[test]
#[ignore = "actual compiled CLI and complete original large-archive ownership path; finite native supervisor required"]
fn native_original_archive_above_half_bank_keeps_full_history_through_publication_and_seal() {
    assert!(BODY_BYTES > BANK_BYTES / 2 && BODY_BYTES < BANK_BYTES);
    let input = tempfile::tempdir().unwrap();
    let path = input.path().join("observed.tar.gz");
    let (digest, samples) = archive(&path, false);
    let url = url::Url::from_file_path(&path).unwrap();
    let source = format!(
        r#"
def _repository(ctx):
    result = ctx.download_and_extract({url:?}, type="tar.gz")
    value = ctx.read("small")
    ctx.file("out", result.sha256 + "|" + value, executable=False)
    ctx.file("BUILD.bazel", "exports_files(['out'])", executable=False)
repository = repository_rule(implementation=_repository)
def _extension(ctx):
    repository(name="proof")
ext = module_extension(implementation=_extension)
"#,
        url = url.as_str(),
    );
    let (workspace, policy) = original_workspace(&source, "out");
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(BANK_BYTES, 512, 8 * 1024 * 1024 * 1024).unwrap(),
    )
    .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    let mut runtime =
        WorkspaceRuntime::new(workspace.path(), crate::runtime::ProcessHostOwner::native())
            .unwrap();
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let run = || {
        runtime.cquery_command_with_bzlmod_inputs(
            "//:use",
            true,
            true,
            policy.clone(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
            &[],
            CommandConfigurationOverlay::new(Arc::from([])),
        )
    };
    let accept = || {
        let accepted = run().unwrap_or_else(|error| {
            panic!(
                "full archive command failed at {}: {error}; bank={:?}",
                runtime.native_demand_sessions.workspace_stage(),
                resources.snapshot()
            )
        });
        assert!(accepted.terminal_for_test().as_ref().is_ok());
        // The caller keeps no terminal or physical lease during the next command.
        drop(accepted);
    };
    let inspect_accepted = || {
        let state = runtime.native_demand_sessions.state.lock().unwrap();
        assert!(matches!(state.phase, NativeDemandLeasePhase::Idle));
        let requests = state.accepted.selected.repository_requests();
        let realizations = requests
            .iter()
            .filter_map(|request| match &request.kind {
                RepositoryMaterializationKind::GeneralWorkspace(realization) => Some(realization),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(realizations.len(), 1);
        let realization = realizations[0];
        let records = realization.transcript().records();
        assert_eq!(records.len(), 4);
        assert!(
            matches!(records[0].request().operation(), RepositoryWorkspaceOperation::Archive(effect) if effect.expected_sha256().is_none())
        );
        assert_eq!(
            records[0].result(),
            &RepositoryWorkspaceResult::Archive(digest)
        );
        assert!(
            matches!(records[1].request().operation(), RepositoryWorkspaceOperation::Read(path) if path == "small")
        );
        let RepositoryWorkspaceNode::File(large) =
            realization.final_state().entry("large").unwrap().node()
        else {
            panic!("complete final state must retain the large file")
        };
        assert_eq!(large.len(), BODY_BYTES);
        assert!(
            large.native_storage_bytes() >= BODY_BYTES,
            "the physical-pressure premise must survive the encoded representation"
        );
        for (index, expected) in [0, BODY_BYTES / 2, BODY_BYTES - 1].into_iter().zip(samples) {
            assert!(large.range_eq(index, &[expected]));
        }
        for record in records {
            let RepositoryWorkspaceNode::File(historical) =
                record.next().entry("large").unwrap().node()
            else {
                panic!("every historical state must retain its complete large body")
            };
            assert!(large.ptr_eq(historical));
        }
        let RepositoryWorkspaceNode::File(out) =
            realization.final_state().entry("out").unwrap().node()
        else {
            panic!("actual Starlark output must be retained")
        };
        assert!(
            out.equals_slice(format!("{}|actual small body\n", hex::encode(digest)).as_bytes())
        );

        let reservation = realization.reservation();
        (
            (reservation.lease(), reservation.instance()),
            large.downgrade(),
        )
    };

    accept();
    let (cold_generation, cold_body) = inspect_accepted();
    assert!(resources.snapshot().retained_bytes >= BODY_BYTES);
    accept();
    let (warm_generation, warm_body) = inspect_accepted();
    assert_ne!(cold_generation.0, warm_generation.0);
    assert_ne!(cold_generation.1, warm_generation.1);
    assert!(
        cold_body
            .upgrade()
            .unwrap()
            .ptr_eq(&warm_body.upgrade().unwrap()),
        "a fresh generation must share the exact earlier paid body"
    );
    drop(cold_body);

    // Replace the source archive in place using the same bounded stream and
    // preserve the logical payload length and all but one payload byte.
    let (changed_digest, changed_samples) = archive(&path, true);
    assert_ne!(changed_digest, digest);
    assert_eq!(changed_samples, [samples[0], samples[1] ^ 1, samples[2]]);
    let error = match run() {
        Ok(_) => {
            panic!("same-length changed body was accepted with less than one body of headroom")
        }
        Err(error) => error,
    };
    assert_eq!(
        runtime.native_demand_sessions.workspace_stage(),
        "trusted_operation"
    );
    assert!(error.to_string().contains("RetainedBytes"), "{error}");
    let (after_refusal, restored_body) = inspect_accepted();
    assert_eq!(after_refusal, warm_generation);
    assert!(
        warm_body
            .upgrade()
            .unwrap()
            .ptr_eq(&restored_body.upgrade().unwrap())
    );
    drop((warm_body, restored_body));

    let peak = resources.snapshot().peak_retained_bytes;
    assert!(peak >= BODY_BYTES && peak <= BANK_BYTES);
    eprintln!("NativeBodyCoverageOriginalFresh body={BODY_BYTES} bank={BANK_BYTES} peak={peak}");
    drop(runtime);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
    assert_eq!(resources.snapshot().native_fds, 0);
    assert_eq!(resources.snapshot().backing_bytes, 0);
}
