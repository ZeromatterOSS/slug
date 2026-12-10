//! Every staged prefix originates in the actual definition/usage/Need producer.
use std::cell::Cell;
use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use selected_tool_source::tests::PROOF_EXTENSION;
use selected_tool_source::tests::write_fixture_module;
use slug_bzlmod_v2::SelectedScratchPayloadBudget;
use slug_bzlmod_v2::SelectedScratchPolicy;
use slug_bzlmod_v2::SelectedScratchResources;
use tempfile::TempDir;

use super::*;
use crate::runtime::ProcessHostOwner;

struct Fixture {
    workspace: TempDir,
    runtime: WorkspaceRuntime,
    key: HostSelectedExtensionScratchPrefixKey,
}
impl Fixture {
    fn new(source: &str) -> Self {
        let workspace = tempfile::tempdir().unwrap();
        write_fixture_module(workspace.path(), PROOF_EXTENSION);
        fs::write(
            workspace.path().join("BUILD.bazel"),
            "exports_files(['marker'])\n",
        )
        .unwrap();
        fs::write(workspace.path().join("marker"), "marker").unwrap();
        fs::write(workspace.path().join("tool"), "actual-source-tool").unwrap();
        fs::write(workspace.path().join("ext.bzl"), source).unwrap();
        let runtime = WorkspaceRuntime::new(workspace.path(), ProcessHostOwner::native()).unwrap();
        let owner = discover_owner(&runtime);
        let key = HostSelectedExtensionScratchPrefixKey::new(
            runtime.repository_materializer.workspace().clone(),
            owner,
            SelectedScratchPolicy::plain(),
        );
        Self {
            workspace,
            runtime,
            key,
        }
    }
    fn replace(&self, source: &str) {
        fs::write(self.workspace.path().join("ext.bzl"), source).unwrap();
    }
    fn restored(&self) {
        let preflight = self.runtime.begin_native_demand_command().unwrap();
        assert!(preflight.path_observations().observations().is_empty());
        assert!(preflight.command.download_results.is_empty());
        NativeDemandAbortGuard::new(preflight.into_command())
            .discard()
            .unwrap();
    }
}

fn discover_owner(runtime: &WorkspaceRuntime) -> Arc<HostSelectedExtensionOwner> {
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let workspace = runtime.repository_materializer.workspace().clone();
    let owner = (0..128)
        .find_map(|_| {
            guard.begin_attempt().unwrap();
            let outcome = runtime.runtime.block_on(async {
                let mut updater = runtime
                    .dice
                    .updater_with_data(guard.attempt_user_computation_data().unwrap());
                guard.inject_attempt(&mut updater).unwrap();
                let mut transaction = runtime.request_revision.commit(updater).await;
                let mapping = transaction
                    .compute(
                        &slug_bzlmod_v2::HostRootRepositoryMappingObservationKey::new(
                            workspace.clone(),
                        ),
                    )
                    .await
                    .unwrap();
                let mapping = match mapping {
                    SourcePreparationOutcome::Need(need) => {
                        guard.seal_retry().unwrap();
                        return Err(need);
                    }
                    SourcePreparationOutcome::Complete(value) => value.unwrap(),
                };
                let requested = mapping
                    .result()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .view()
                    .unwrap()
                    .mapping()
                    .find(|(name, _)| name.as_str() == "proof")
                    .unwrap()
                    .1
                    .clone();
                let demand = transaction
                    .compute(
                        &slug_bzlmod_v2::HostSelectedExtensionDemandObservationKey::new(
                            workspace.clone(),
                            requested,
                        ),
                    )
                    .await
                    .unwrap();
                guard.seal_retry().unwrap();
                match demand {
                    SourcePreparationOutcome::Need(need) => Err(need),
                    SourcePreparationOutcome::Complete(value) => Ok(value
                        .unwrap()
                        .result()
                        .as_ref()
                        .as_ref()
                        .unwrap()
                        .owner()
                        .clone()),
                }
            });
            runtime.runtime.block_on(runtime.dice.wait_for_idle());
            match outcome {
                Ok(owner) => Some(owner),
                Err(need) => {
                    guard.progress(&need).unwrap();
                    None
                }
            }
        })
        .expect("genuine root definition/usage resolves owner");
    guard.discard().unwrap();
    owner
}

fn program(value: &str) -> String {
    format!(
        r#"
def impl(ctx):
    path = ctx.path('out').get_child('config.json')
    ctx.file(path, 'overwritten', executable=False)
    ctx.file(path, '{value}', executable=True)
    ctx.execute(['tool', path, '--flag'], environment={{'EMPTY':'', 'REMOVE':None}}, working_directory='out', quiet=False)
    fail('post-boundary must never execute')
ext = module_extension(implementation=impl)
"#
    )
}

#[test]
fn native_scratch_real_program_overwrite_modes_a_b_a_and_last_drop() {
    let fixture = Fixture::new(&program("producer-a"));
    let first = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    let stage = first.test_path().to_owned();
    assert_eq!(
        fs::read(stage.join("out/config.json")).unwrap(),
        b"producer-a"
    );
    assert_eq!(
        fs::metadata(stage.join("out/config.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o755
    );
    assert_eq!(
        fs::metadata(stage.join("out"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o755
    );
    let process = first.observed().prefix().process();
    assert_eq!(
        process.arguments()[1].spelling(),
        "/__slug_module/out/config.json"
    );
    assert!(process.arguments()[1].scratch_path().is_some());
    assert_eq!(process.cwd(), "/__slug_module/out");
    assert!(!process.quiet());
    assert_eq!(process.environment()[0].value(), Some(""));
    assert_eq!(process.environment()[1].value(), None);
    let warm = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(first.observed().prefix(), warm.observed().prefix());
    fixture.replace(&program("producer-b-longer"));
    let changed = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(
        fs::read(changed.test_path().join("out/config.json")).unwrap(),
        b"producer-b-longer"
    );
    assert_ne!(first.observed().prefix(), changed.observed().prefix());
    fixture.replace(&program("producer-a"));
    let restored = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(first.observed().prefix(), restored.observed().prefix());
    let held = first.dupe();
    drop(first);
    assert!(stage.exists());
    drop(held);
    assert!(!stage.exists());
    drop((warm, changed, restored));
    assert_eq!(fixture.runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
#[ignore = "actual compiled CLI scratch-volume setup; finite native supervisor and SLUG_V2_BIN required"]
fn selected_scratch_volume_seeds_after_reap_and_enforces_kernel_quotas() {
    use std::os::fd::AsRawFd;

    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::dice::source_service::SourceServiceScope;
    use crate::runtime::repository_physical_root::PhysicalRootError;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;
    use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;
    use crate::runtime::repository_root_io::RootIo;
    use crate::runtime::repository_root_io::RootIoLimits;
    use crate::runtime::repository_root_io::WriteMode;

    let source = program("after-reap");
    let fixture = Fixture::new(&source);
    let artifact = fixture.workspace.path().join("artifact.bin");
    let artifact_bytes = b"verified download";
    fs::write(&artifact, artifact_bytes).unwrap();
    let checksum = hex::encode(sha2::Sha256::digest(artifact_bytes));
    let source = source.replace(
        "    ctx.execute",
        &format!(
            "    ctx.download(url='file://{}', output=ctx.path('out/generator'), sha256='{checksum}', executable=True)\n    ctx.execute",
            artifact.display()
        ),
    );
    fixture.replace(&source);
    let prefix = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    let workspace = fixture.key.workspace().clone();
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(128 << 20, 256, 512 << 20).unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(25);
    let scope = SourceServiceScope::new_command(
        workspace.clone(),
        deadline,
        deadline + Duration::from_secs(3),
        SourceServiceLimits::default(),
        resources.clone(),
    )
    .unwrap();
    let command = RepositoryWorkspaceCommand::new(
        workspace,
        1,
        slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(1, 1 << 20, 1 << 20).unwrap(),
        resources.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    let init = || {
        fixture
            .runtime
            .runtime
            .block_on(command.initialize_selected_scratch(prefix.observed().dupe(), &|| true))
    };
    let original_usage = resources.snapshot();
    let first = init().unwrap();
    let second = init().unwrap();
    assert!(matches!(
        init(),
        Err(PhysicalRootError::ResourceLimit {
            bank:
                crate::runtime::repository_physical_root::NativeResourceBank::SelectedScratchSlots,
            used: 2,
            requested: 1,
            limit: 2,
        })
    ));
    assert_eq!(resources.snapshot().backing_bytes, 2 * (128 << 20));
    let limits = RootIoLimits {
        max_path_bytes: 4096,
        max_name_bytes: 255,
        max_depth: 32,
        max_entries: 4096,
        max_directory_name_bytes: 1 << 20,
        max_file_bytes: 32 << 20,
        max_link_bytes: 0,
    };
    let first_io = RootIo::new(first.root_for_test(), limits).unwrap();
    let mut config = first_io
        .open_read_regular(Path::new("out/config.json"))
        .unwrap();
    let mut bytes = Vec::new();
    config.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"after-reap");
    assert_eq!(
        config.metadata().unwrap().permissions().mode() & 0o7777,
        0o755
    );
    drop(config);
    let mut generator = first_io
        .open_read_regular(Path::new("out/generator"))
        .unwrap();
    bytes.clear();
    generator.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, artifact_bytes);
    assert_eq!(
        generator.metadata().unwrap().permissions().mode() & 0o7777,
        0o755
    );
    drop(generator);

    // The payload and inode limits are imposed by tmpfs on the received root,
    // independently of the semantic limits used while replaying the prefix.
    let alloc = |file: &File, len| {
        let rc = unsafe { libc::fallocate(file.as_raw_fd(), 0, 0, len) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    for n in 0..4 {
        let file = first_io
            .open_write_regular(Path::new(&format!("bytes-{n}")), WriteMode::CreateNew)
            .unwrap();
        // The two small seeded files already occupy one page each.
        alloc(&file, (32 << 20) - if n == 3 { 8192 } else { 0 }).unwrap();
    }
    let extra = first_io
        .open_write_regular(Path::new("extra-byte"), WriteMode::CreateNew)
        .unwrap();
    assert_eq!(
        alloc(&extra, 1).unwrap_err().raw_os_error(),
        Some(libc::ENOSPC)
    );
    drop(extra);
    let second_io = RootIo::new(second.root_for_test(), limits).unwrap();
    // tmpfs can also charge directory entries against its inode budget.
    let first_refusal = (0..4096)
        .find(|n| {
            let name = format!("inode-{n:04}");
            match second_io.open_write_regular(Path::new(&name), WriteMode::CreateNew) {
                Ok(_) => false,
                Err(error) => {
                    assert_eq!(error.raw_os_error(), Some(libc::ENOSPC));
                    true
                }
            }
        })
        .expect("kernel must stop accepting entries within the inode quota");
    assert!(first_refusal > 0);
    assert!(second.free_inode_units_for_test() <= 1);
    second_io.unlink(Path::new("inode-0000")).unwrap();
    let refused_name = format!("inode-{first_refusal:04}");
    drop(
        second_io
            .open_write_regular(Path::new(&refused_name), WriteMode::CreateNew)
            .unwrap(),
    );
    assert_eq!(
        second_io
            .open_write_regular(Path::new("inode-0000"), WriteMode::CreateNew)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ENOSPC)
    );
    drop(first);
    let replacement = init().unwrap();
    drop((second, replacement));
    let after = resources.snapshot();
    assert_eq!(after.backing_bytes, original_usage.backing_bytes);
    assert_eq!(after.native_fds, original_usage.native_fds);
    assert_eq!(after.retained_bytes, original_usage.retained_bytes);
}

fn label_program() -> &'static str {
    r#"
def impl(ctx):
    tool = ctx.path(Label('//:marker')).dirname.get_child('tool')
    missing = ctx.getenv('EXPLICIT_ABSENT')
    config = ctx.path('config.json')
    ctx.file(config, str(tool), executable=False)
    ctx.execute([tool, config], environment={'MISSING':missing})
ext = module_extension(implementation=impl)
"#
}

#[test]
fn native_scratch_label_getenv_download_need_full_origin_and_restore() {
    let fixture = Fixture::new(label_program());
    let artifact = fixture.workspace.path().join("artifact.bin");
    fs::write(&artifact, b"genuine-checksummed-generator").unwrap();
    let checksum = hex::encode(sha2::Sha256::digest(b"genuine-checksummed-generator"));
    fixture.replace(&format!(
        r#"
def impl(ctx):
    tool = ctx.path(Label('//:marker')).dirname.get_child('tool')
    ctx.getenv('EXPLICIT_ABSENT')
    generator = ctx.path('generator')
    ctx.download(url='file://{}', output=generator, sha256='{checksum}', executable=True)
    config = ctx.path('config.json')
    ctx.file(config, str(tool), executable=False)
    ctx.execute([generator, tool, config], environment={{'REMOVE':None, 'EMPTY':''}})
ext = module_extension(implementation=impl)
"#,
        artifact.display()
    ));
    let definition = fixture.workspace.path().join("ext.bzl");
    let demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(definition.clone()).unwrap(),
        PathObservationOperation::Lstat,
    );
    let next_mtime = Cell::new(UNIX_EPOCH);
    let refreshed = RefCell::new(None);
    let result = fixture
        .runtime
        .stage_selected_scratch_source_inner(
            fixture.key.clone(),
            Some(&|phase| {
                match phase {
                    StagePhase::BeforeRefresh => {
                        // This leaf requires exact metadata. Parent traversal can
                        // legitimately ignore changes to unrelated siblings.
                        let mtime = next_mtime.get();
                        fs::File::open(&definition)
                            .unwrap()
                            .set_modified(mtime)
                            .unwrap();
                        next_mtime.set(mtime + Duration::from_secs(1));
                    }
                    StagePhase::Refreshed { previous, fresh } => {
                        assert_eq!(previous.observations().len(), fresh.observations().len());
                        assert!(
                            previous
                                .observations()
                                .keys()
                                .zip(fresh.observations().keys())
                                .all(|(left, right)| left == right)
                        );
                        if let Some(old) = previous.get(&demand) {
                            let current = fresh.get(&demand).unwrap();
                            assert_ne!(
                                old, current,
                                "complete raw refresh includes changed definition metadata"
                            );
                            *refreshed.borrow_mut() = Some(current.dupe());
                        }
                    }
                    _ => {}
                }
                Ok(())
            }),
        )
        .unwrap();
    assert_eq!(
        result.observed().observations().get(&demand),
        refreshed.borrow().as_ref()
    );
    assert!(
        refreshed.borrow().is_some(),
        "normal certificate derives from refreshed raw facts"
    );
    assert_eq!(
        fs::read(result.test_path().join("generator")).unwrap(),
        b"genuine-checksummed-generator"
    );
    assert_eq!(
        fs::metadata(result.test_path().join("generator"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o755
    );
    assert_eq!(
        fs::read_to_string(result.test_path().join("config.json")).unwrap(),
        fixture.workspace.path().join("tool").to_str().unwrap()
    );
    assert_eq!(result.observed().download_requests().len(), 1);
    assert_eq!(result.observed().label_sources().len(), 3);
    assert!(
        result.observed().prefix().process().arguments()[1]
            .external_path()
            .is_some()
    );
    assert_eq!(result.observed().inputs().owner(), fixture.key.owner());
    let payload = fixture.runtime.scratch_resources.payload_budget().dupe();
    let descriptor = fixture.runtime.scratch_resources.descriptor_budget().dupe();
    let path = result.test_path().to_owned();
    fixture.restored();
    drop(fixture);
    // Neither runtime nor transaction lifetime may retire the live source lease.
    assert!(path.exists());
    assert!(payload.used_bytes() >= b"genuine-checksummed-generator".len());
    assert!(descriptor.used_bytes() >= 4352);
    drop(result);
    assert!(!path.exists());
    // The physical lease is already gone. Engine actor shutdown may still own
    // normal cached prefix values; observe their actual last-Drop reservations
    // retiring, without clearing history or changing either strict zero gate.
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    while (payload.used_bytes() != 0 || descriptor.used_bytes() != 0) && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(payload.used_bytes(), 0);
    assert_eq!(descriptor.used_bytes(), 0);
}

#[test]
fn native_scratch_final_full_build_frontier_stale_and_recovery() {
    let fixture = Fixture::new(label_program());
    let stage = RefCell::new(None);
    let error = fixture.runtime.stage_selected_scratch_source_inner(fixture.key.clone(), Some(&|phase| {
        match phase {
            StagePhase::Prepared(path) => *stage.borrow_mut() = Some(path.to_owned()),
            StagePhase::AfterCopy => fs::write(fixture.workspace.path().join("BUILD.bazel"),
                "exports_files(['marker'])\n# current package frontier changed outside staged tree\n").unwrap(),
            _ => {}
        }
        Ok(())
    })).unwrap_err();
    assert!(
        matches!(error, NativeDemandSessionError::Computation(ref error)
        if matches!(error.downcast_ref::<ScratchSourceFailure>(), Some(ScratchSourceFailure::StaleSource)))
    );
    assert!(!stage.borrow().as_ref().unwrap().exists());
    assert_eq!(fixture.runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();
    fs::write(
        fixture.workspace.path().join("BUILD.bazel"),
        "exports_files(['marker'])\n",
    )
    .unwrap();
    let recovered = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(
        fs::read_to_string(recovered.test_path().join("config.json")).unwrap(),
        fixture.workspace.path().join("tool").to_str().unwrap()
    );
}

#[test]
fn native_scratch_mid_copy_cancel_error_cleanup_and_restoration() {
    let fixture = Fixture::new(&program(&"x".repeat(128 * 1024)));
    let stage = RefCell::new(None);
    let chunks = Cell::new(0);
    let error = fixture
        .runtime
        .stage_selected_scratch_source_inner(
            fixture.key.clone(),
            Some(&|phase| {
                match phase {
                    StagePhase::Prepared(path) => *stage.borrow_mut() = Some(path.to_owned()),
                    StagePhase::Chunk => {
                        chunks.set(chunks.get() + 1);
                        if chunks.get() == 2 {
                            return Err(failure(ScratchSourceFailure::Cancelled));
                        }
                    }
                    _ => {}
                }
                Ok(())
            }),
        )
        .unwrap_err();
    assert_eq!(chunks.get(), 2);
    assert!(
        matches!(error, NativeDemandSessionError::Computation(ref error)
        if matches!(error.downcast_ref::<ScratchSourceFailure>(), Some(ScratchSourceFailure::Cancelled)))
    );
    assert!(!stage.borrow().as_ref().unwrap().exists());
    assert_eq!(fixture.runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();
    let recovered = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(
        fs::read(recovered.test_path().join("out/config.json"))
            .unwrap()
            .len(),
        128 * 1024
    );
    // Exercise the actual writer's active callback, after a real partial large
    // write, independently of the driver error-injection hook above.
    let baseline = fixture
        .runtime
        .scratch_resources
        .descriptor_budget()
        .used_bytes();
    let owned = PreparedStage::new(&fixture.runtime, None).unwrap();
    let copy_active = Cell::new(true);
    let chunks = Cell::new(0);
    let error = write_prefix(
        &owned.owner.as_ref().unwrap().root,
        recovered.observed().prefix(),
        &fixture.runtime,
        &|| {
            if copy_active.get() {
                Ok(())
            } else {
                Err(failure(ScratchSourceFailure::Cancelled))
            }
        },
        Some(&|phase| {
            if matches!(phase, StagePhase::Chunk) {
                chunks.set(chunks.get() + 1);
                if chunks.get() == 2 {
                    copy_active.set(false);
                }
            }
            Ok(())
        }),
    )
    .unwrap_err();
    assert_eq!(chunks.get(), 2);
    assert!(
        matches!(error, NativeDemandSessionError::Computation(ref error)
        if matches!(error.downcast_ref::<ScratchSourceFailure>(), Some(ScratchSourceFailure::Cancelled)))
    );
    let owned_path = owned
        .owner
        .as_ref()
        .unwrap()
        .stage
        .as_ref()
        .unwrap()
        .path()
        .to_owned();
    drop(owned);
    assert!(!owned_path.exists());
    assert_eq!(
        fixture
            .runtime
            .scratch_resources
            .descriptor_budget()
            .used_bytes(),
        baseline
    );
    drop(recovered);
    let stage = RefCell::new(None);
    let error = fixture
        .runtime
        .stage_selected_scratch_source_inner(
            fixture.key.clone(),
            Some(&|phase| {
                match phase {
                    StagePhase::Prepared(path) => *stage.borrow_mut() = Some(path.to_owned()),
                    StagePhase::BeforeCopy => {
                        let root = stage.borrow();
                        fs::write(
                            root.as_ref().unwrap().join("out"),
                            b"non-directory collision",
                        )
                        .unwrap();
                    }
                    _ => {}
                }
                Ok(())
            }),
        )
        .unwrap_err();
    assert!(
        matches!(error, NativeDemandSessionError::Computation(ref error)
        if matches!(error.downcast_ref::<ScratchSourceFailure>(), Some(ScratchSourceFailure::Io(_))))
    );
    assert!(!stage.borrow().as_ref().unwrap().exists());
    assert_eq!(fixture.runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();
}

#[test]
fn native_scratch_foreign_workspace_and_physical_budget_repair() {
    let mut fixture = Fixture::new(&program("physical-budget-payload"));
    let foreign = Fixture::new(&program("foreign"));
    let phases = Cell::new(0);
    assert!(
        fixture
            .runtime
            .stage_selected_scratch_source_inner(
                foreign.key.clone(),
                Some(&|_| {
                    phases.set(phases.get() + 1);
                    Ok(())
                })
            )
            .is_err()
    );
    assert_eq!(
        phases.get(),
        0,
        "foreign workspace must precede empty stage/source effects"
    );
    let resources = fixture.runtime.scratch_resources.dupe();
    fixture.runtime.scratch_resources = SelectedScratchResources::new(
        SelectedScratchPayloadBudget::new(1),
        resources.descriptor_budget().dupe(),
    );
    assert!(
        fixture
            .runtime
            .stage_selected_scratch_source(fixture.key.clone())
            .is_err()
    );
    assert_eq!(fixture.runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();
    fixture.runtime.scratch_resources = resources;
    let restored = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(
        fs::read(restored.test_path().join("out/config.json")).unwrap(),
        b"physical-budget-payload"
    );
    fixture.restored();
}

#[test]
fn native_scratch_whole_frontier_current_batch_refuses_before_source_open() {
    let fixture = Fixture::new(label_program());
    let runtime = &fixture.runtime;
    // Empty credited stage precedes all ordinary ancestor observations, including
    // this test's independently driven real checkpoint attempt.
    let stage = PreparedStage::new(runtime, None).unwrap();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    let (observed, selected) = (0..128)
        .find_map(|_| {
            guard.begin_attempt().unwrap();
            let attempt = runtime
                .runtime
                .block_on(prefix_attempt(runtime, &mut guard, &fixture.key, deadline))
                .unwrap();
            runtime.runtime.block_on(runtime.dice.wait_for_idle());
            match attempt {
                PrefixAttempt::Need(need) => {
                    guard.progress(&need).unwrap();
                    None
                }
                PrefixAttempt::Complete(observed, selected) => Some((observed, selected)),
            }
        })
        .expect("actual normal checkpoint completed");
    let reachable = selected.sidecars().demands();
    validate(
        guard.command(),
        &fixture.key,
        &observed,
        reachable,
        deadline,
    )
    .unwrap();
    let missing = observed
        .observations()
        .observations()
        .keys()
        .last()
        .unwrap()
        .clone();
    assert!(observed.observations().observations().len() > 1);
    let original = guard.command().path_observations.dupe();
    guard.command.as_mut().unwrap().path_observations = PathObservationEpoch::from_shared(
        original
            .observations()
            .iter()
            .filter(|(demand, _)| *demand != &missing)
            .map(|(demand, value)| (demand.clone(), value.dupe())),
    )
    .unwrap();
    // The named source authority is unavailable; a factory/open would fail.
    // The entire current-row batch must instead refuse before reaching that IO.
    let hidden = fixture.workspace.path().with_extension("source-hidden");
    fs::rename(fixture.workspace.path(), &hidden).unwrap();
    let error = validate(
        guard.command(),
        &fixture.key,
        &observed,
        reachable,
        deadline,
    )
    .unwrap_err();
    fs::rename(&hidden, fixture.workspace.path()).unwrap();
    assert!(
        matches!(error, NativeDemandSessionError::Computation(ref error)
        if matches!(error.downcast_ref::<ScratchSourceFailure>(), Some(ScratchSourceFailure::Unauthorized)))
    );
    guard.command.as_mut().unwrap().path_observations = original;
    drop(selected);
    guard.discard().unwrap();
    let path = stage
        .owner
        .as_ref()
        .unwrap()
        .stage
        .as_ref()
        .unwrap()
        .path()
        .to_owned();
    drop(stage);
    assert!(!path.exists());
    fixture.restored();
}

#[test]
fn native_scratch_immutable_label_writer_pin_survives_discard_and_last_drop() {
    let mut fixture = Fixture::new(
        r#"
def _tools(ctx):
    ctx.file('REPO.bazel', '')
    ctx.file('BUILD.bazel', "exports_files(['marker'])\n")
    ctx.file('marker', 'producer-marker')
    ctx.file('bin/tool', 'producer-tool', executable=True)
tools_repo = repository_rule(implementation=_tools)
def _producer(ctx):
    tools_repo(name='tools')
producer = module_extension(implementation=_producer)
path_tag = tag_class(attrs={'file':attr.label()})
def _consumer(ctx):
    for module in ctx.modules:
        for tag in module.tags.path:
            tool = ctx.path(tag.file).dirname.get_child('bin/tool')
            config = ctx.path('config.json')
            ctx.file(config, str(tool), executable=False)
            ctx.execute([tool, config])
    fail('missing authentic root tag')
ext = module_extension(implementation=_consumer, tag_classes={'path':path_tag})
"#,
    );
    let module = fs::read_to_string(fixture.workspace.path().join("MODULE.bazel")).unwrap();
    fs::write(
        fixture.workspace.path().join("MODULE.bazel"),
        module.replace(
            "use_repo(e, proof='proof')\n",
            "use_repo(e, proof='proof')\nb=use_extension('//:ext.bzl','producer')\nuse_repo(b, tools='tools')\ne.path(file='@tools//:marker')\n",
        ),
    )
    .unwrap();
    fixture.key = HostSelectedExtensionScratchPrefixKey::new(
        fixture.runtime.repository_materializer.workspace().clone(),
        discover_owner(&fixture.runtime),
        SelectedScratchPolicy::plain(),
    );
    let lease = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(lease.observed().label_sources().len(), 3);
    let selected = lease.observed().label_sources().last().unwrap().selection();
    let (request, result) = selected
        .repository()
        .expect("normally selected generated owner");
    let slug_bzlmod_v2::RepositoryMaterialization::Immutable {
        generation_root,
        observation_instance,
        ..
    } = result
    else {
        panic!("actual writer must produce immutable source")
    };
    let root = generation_root.clone();
    assert_eq!(selected.image_key().anchor_root().as_path(), &root);
    assert_eq!(
        selected.image_key().namespace(),
        PathObservationNamespace::Materialization(*observation_instance)
    );
    let slug_bzlmod_v2::RepositoryMaterializationKind::GeneratedFileEffects(plan) = &request.kind
    else {
        panic!("normal repository-rule writer plan")
    };
    for effect in plan.effects() {
        assert_eq!(
            fs::read(root.join(effect.path())).unwrap(),
            effect.content()
        );
    }
    let tool = root.join("bin/tool");
    assert_eq!(selected.selected_file().as_path(), tool);
    assert_eq!(
        fs::read_to_string(lease.test_path().join("config.json")).unwrap(),
        tool.to_str().unwrap()
    );
    assert_eq!(
        lease.observed().prefix().process().arguments()[0].spelling(),
        tool.to_str().unwrap()
    );
    assert!(
        lease.observed().prefix().process().arguments()[0]
            .external_path()
            .is_some()
    );
    fixture.restored();
    let stage = lease.test_path().to_owned();
    let held = lease.dupe();
    drop(lease);
    drop(fixture);
    // The command/session/runtime are gone. Only the actual lease owns the
    // factory-minted source pin and private staged bytes now.
    assert_eq!(fs::read(&tool).unwrap(), b"producer-tool");
    assert!(stage.exists());
    drop(held);
    assert!(!stage.exists());
    assert!(!root.exists());
}

#[test]
fn raw_refresh_admits_one_descriptor_debit_and_reobserves_host_bytes() {
    let fixture = Fixture::new(&program("quota"));
    let runtime = &fixture.runtime;
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let command = guard.command.as_mut().unwrap();
    let path = fixture.workspace.path().join("marker");
    let demand = PathObservationDemand::new(
        slug_workspace_v2::PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(path.clone()).unwrap(),
        PathObservationOperation::FileBytes,
    );
    command.path_observations =
        input_image_bridge::observe_command_paths(command, vec![demand.dupe()]).unwrap();
    let prior = command.path_observations.dupe();
    let budget = runtime.image_resources.descriptor_budget();
    assert!(budget.same_instance(runtime.scratch_resources.descriptor_budget()));
    let charge = reserve_raw_refresh(command, "observe_raw", std::iter::once(&demand))
        .unwrap()
        .charged_bytes();
    let mut held = budget
        .try_reserve(budget.limit_bytes() - budget.used_bytes() - charge)
        .unwrap();
    {
        let _refresh =
            reserve_raw_refresh(command, "observe_raw", std::iter::once(&demand)).unwrap();
        // The legacy image bridge would reserve the raw batch a second time.
        assert!(matches!(
            input_image_bridge::observe_command_paths(command, vec![demand.dupe()]),
            Err(NativeDemandSessionError::InputImage(_))
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    refresh_after_progress(command, deadline, None).unwrap();
    assert!(command.path_observations.shares_observations(&prior));
    fs::write(&path, b"edited").unwrap();
    refresh_after_progress(command, deadline, None).unwrap();
    assert!(matches!(
        command.path_observations.get(&demand).unwrap().as_ref(),
        PathObservationResult::FileBytes(PathOperationResult::Present(bytes))
            if bytes.as_ref() == b"edited"
    ));

    let fresh = command.path_observations.dupe();
    held.try_grow(1).unwrap();
    fs::write(&path, b"third!").unwrap();
    let error = repository_execute_refresh_context(
        refresh_after_progress(command, deadline, None).unwrap_err(),
    );
    let NativeDemandSessionError::Computation(cause) = &error else {
        panic!("expected typed refresh descriptor failure");
    };
    assert!(matches!(
        cause.downcast_ref::<ScratchSourceFailure>(),
        Some(ScratchSourceFailure::RefreshDescriptor {
            stage: "observe_raw",
            rows: 1,
            refusal: ImageDescriptorBudgetRefusal::Limit { used, requested, limit },
        }) if *requested == charge && limit - used == charge - 1
    ));
    assert!(error.to_string().contains(&format!(
        "debit_bytes={charge}, remaining_bytes={}",
        charge - 1
    )));
    assert!(!error.to_string().contains("marker"));
    assert!(command.path_observations.shares_observations(&fresh));
    drop(held);
    guard.discard().unwrap();
}

#[test]
fn native_scratch_descriptor_and_logical_exhaustion_repair() {
    let mut fixture = Fixture::new(&program("quota"));
    let descriptor = fixture.runtime.scratch_resources.descriptor_budget().dupe();
    let baseline = descriptor.used_bytes();
    let credit = descriptor
        .try_reserve(descriptor.limit_bytes() - baseline)
        .unwrap();
    let phases = Cell::new(0);
    let error = fixture
        .runtime
        .stage_selected_scratch_source_inner(
            fixture.key.clone(),
            Some(&|_| {
                phases.set(phases.get() + 1);
                Ok(())
            }),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        NativeDemandSessionError::InputImage(
            input_image::InputImageCaptureError::DescriptorBudget(_)
        )
    ));
    assert_eq!(
        phases.get(),
        0,
        "descriptor refusal precedes stage creation and command/source IO"
    );
    drop(credit);
    assert_eq!(descriptor.used_bytes(), baseline);
    fixture.restored();

    let occurrence = (b"overwritten".len() + b"quota".len()) as u64;
    fixture.runtime.image_resources =
        input_image::WorkspaceImageResources::new(descriptor, occurrence);
    let first = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(
        first.observed().prefix().occurrence_bytes() as u64,
        occurrence
    );
    assert_eq!(
        fixture.runtime.image_resources.logical_bytes_used(),
        occurrence
    );
    let refused_stage = RefCell::new(None);
    let error = fixture
        .runtime
        .stage_selected_scratch_source_inner(
            fixture.key.clone(),
            Some(&|phase| {
                if let StagePhase::Prepared(path) = phase {
                    *refused_stage.borrow_mut() = Some(path.to_owned());
                }
                Ok(())
            }),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        NativeDemandSessionError::InputImage(
            input_image::InputImageCaptureError::LogicalByteBudget
        )
    ));
    assert!(!refused_stage.borrow().as_ref().unwrap().exists());
    assert_eq!(
        fixture.runtime.image_resources.logical_bytes_used(),
        occurrence
    );
    fixture.restored();
    let held = first.dupe();
    drop(first);
    assert_eq!(
        fixture.runtime.image_resources.logical_bytes_used(),
        occurrence
    );
    drop(held);
    assert_eq!(fixture.runtime.image_resources.logical_bytes_used(), 0);
    let repaired = fixture
        .runtime
        .stage_selected_scratch_source(fixture.key.clone())
        .unwrap();
    assert_eq!(
        fs::read(repaired.test_path().join("out/config.json")).unwrap(),
        b"quota"
    );
    drop(repaired);
    assert_eq!(fixture.runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();
}

#[test]
fn borrowed_scratch_copy_and_promotion_refusals_retain_owner_credit_and_deny_retry() {
    let fixture = Fixture::new(
        "def impl(ctx):\n    ctx.file('copied','first',executable=False)\n    ctx.file('blocked/second','second',executable=False)\n    ctx.execute(['tool','copied'])\next=module_extension(implementation=impl)\n",
    );
    let runtime = &fixture.runtime;
    let budget = runtime.scratch_resources.descriptor_budget();
    // Every empty output directory precedes real ordinary ancestor observations.
    let mut copy_stage = PreparedStage::new(runtime, None).unwrap();
    let mut promotion_stage = PreparedStage::new(runtime, None).unwrap();
    let copy_path = copy_stage
        .owner
        .as_ref()
        .unwrap()
        .stage
        .as_ref()
        .unwrap()
        .path()
        .to_owned();
    let promotion_path = promotion_stage
        .owner
        .as_ref()
        .unwrap()
        .stage
        .as_ref()
        .unwrap()
        .path()
        .to_owned();
    fs::write(copy_path.join("blocked"), b"non-directory collision").unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    let complete = |guard: &mut NativeDemandAbortGuard<'_>| {
        (0..128)
            .find_map(|_| {
                guard.begin_attempt().unwrap();
                let result = runtime
                    .runtime
                    .block_on(prefix_attempt(runtime, guard, &fixture.key, deadline))
                    .unwrap();
                runtime.runtime.block_on(runtime.dice.wait_for_idle());
                match result {
                    PrefixAttempt::Need(need) => {
                        guard.progress(&need).unwrap();
                        None
                    }
                    PrefixAttempt::Complete(observed, selected) => Some((observed, selected)),
                }
            })
            .expect("actual normal checkpoint completed")
    };
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let (observed, selected) = complete(&mut guard);
    let reachable = selected.sidecars().demands();
    validate(
        guard.command(),
        &fixture.key,
        &observed,
        reachable,
        deadline,
    )
    .unwrap();
    let bytes = observed.prefix().occurrence_bytes() as u64;
    assert!(bytes > 0);
    let charge = copy_stage.reservation.as_ref().unwrap().charged_bytes();
    let error = copy_stage
        .capture_retaining(
            guard.command(),
            &fixture.key,
            observed.dupe(),
            reachable,
            deadline,
        )
        .unwrap_err();
    assert!(matches!(error,NativeDemandSessionError::Computation(ref e)
        if matches!(e.downcast_ref::<ScratchSourceFailure>(),Some(ScratchSourceFailure::Io(_)))));
    assert!(copy_stage.attempted);
    assert!(copy_stage.owner.is_some());
    assert_eq!(
        copy_stage.reservation.as_ref().unwrap().charged_bytes(),
        charge
    );
    assert_eq!(fs::read(copy_path.join("copied")).unwrap(), b"first");
    assert!(copy_path.exists());
    assert_eq!(runtime.image_resources.logical_bytes_used(), bytes);

    // Exercise the borrowed promotion leaf with an actually copied and verified
    // normal prefix. No hand-built prefix/certificate or replacement owner is used.
    verify_current(
        guard.command(),
        &fixture.key,
        &observed,
        reachable,
        deadline,
    )
    .unwrap();
    promotion_stage.attempted = true;
    pin_sources(guard.command(), &observed, &mut promotion_stage, deadline).unwrap();
    promotion_stage.owner.as_mut().unwrap().logical =
        Some(runtime.image_resources.reserve_logical(bytes).unwrap());
    write_prefix(
        &promotion_stage.owner.as_ref().unwrap().root,
        observed.prefix(),
        runtime,
        &|| active(guard.command(), deadline),
        None,
    )
    .unwrap();
    verify_current(
        guard.command(),
        &fixture.key,
        &observed,
        reachable,
        deadline,
    )
    .unwrap();
    promotion_stage.owner.as_mut().unwrap().observed = Some(observed.dupe());
    use std::os::fd::AsRawFd;
    let actual_fd = promotion_stage.owner.as_ref().unwrap().root.as_raw_fd();
    let original_charge = promotion_stage
        .reservation
        .as_ref()
        .unwrap()
        .charged_bytes();
    let pressure = budget
        .try_reserve(budget.limit_bytes() - budget.used_bytes())
        .unwrap();
    let error = promotion_stage.promote().unwrap_err();
    assert!(matches!(
        error,
        NativeDemandSessionError::InputImage(
            input_image::InputImageCaptureError::DescriptorBudget(
                slug_workspace_v2::ImageDescriptorBudgetError::ResourceLimit
            )
        )
    ));
    assert_eq!(
        promotion_stage.owner.as_ref().unwrap().root.as_raw_fd(),
        actual_fd
    );
    assert_eq!(
        promotion_stage.owner.as_ref().unwrap().observed.as_ref(),
        Some(&observed)
    );
    assert_eq!(
        promotion_stage
            .reservation
            .as_ref()
            .unwrap()
            .charged_bytes(),
        original_charge
    );
    assert_eq!(budget.used_bytes(), budget.limit_bytes());
    assert_eq!(
        fs::read(promotion_path.join("blocked/second")).unwrap(),
        b"second"
    );
    assert_eq!(runtime.image_resources.logical_bytes_used(), 2 * bytes);
    drop(pressure);
    let retained_credit = budget.used_bytes();
    // An absent source would make frontier I/O fail; both attempted cells must
    // instead reject at admission even after the external pressure is released.
    let hidden = fixture
        .workspace
        .path()
        .with_extension("borrowed-source-hidden");
    fs::rename(fixture.workspace.path(), &hidden).unwrap();
    for stage in [&mut copy_stage, &mut promotion_stage] {
        let error = stage
            .capture_retaining(
                guard.command(),
                &fixture.key,
                observed.dupe(),
                reachable,
                deadline,
            )
            .unwrap_err();
        assert!(matches!(error,NativeDemandSessionError::Computation(ref e)
            if matches!(e.downcast_ref::<ScratchSourceFailure>(),Some(ScratchSourceFailure::Unauthorized))));
    }
    fs::rename(&hidden, fixture.workspace.path()).unwrap();
    assert_eq!(budget.used_bytes(), retained_credit);
    assert!(copy_path.exists() && promotion_path.exists());
    drop(selected);
    guard.discard().unwrap();
    // Real discard/restoration does not own or prematurely retire either cell.
    assert!(copy_path.exists() && promotion_path.exists());
    assert_eq!(runtime.image_resources.logical_bytes_used(), 2 * bytes);
    drop(copy_stage);
    assert!(!copy_path.exists() && promotion_path.exists());
    assert_eq!(runtime.image_resources.logical_bytes_used(), bytes);
    drop(promotion_stage);
    assert!(!promotion_path.exists());
    assert_eq!(runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();

    // A new cell and fresh normal transaction repair the refusals; the old
    // attempted cells were never reused or granted a read capability.
    let mut fresh = PreparedStage::new(runtime, None).unwrap();
    let mut guard = NativeDemandAbortGuard::new(
        runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    let (observed, selected) = complete(&mut guard);
    let lease = fresh
        .capture_retaining(
            guard.command(),
            &fixture.key,
            observed,
            selected.sidecars().demands(),
            deadline,
        )
        .unwrap();
    let repaired_path = lease.test_path().to_owned();
    assert_eq!(fs::read(repaired_path.join("copied")).unwrap(), b"first");
    assert_eq!(
        fs::read(repaired_path.join("blocked/second")).unwrap(),
        b"second"
    );
    assert!(fresh.owner.is_none() && fresh.reservation.is_none());
    drop(selected);
    guard.discard().unwrap();
    drop(fresh);
    assert!(repaired_path.exists());
    drop(lease);
    assert!(!repaired_path.exists());
    assert_eq!(runtime.image_resources.logical_bytes_used(), 0);
    fixture.restored();
}
