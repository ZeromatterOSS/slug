use std::time::Duration;
use std::time::Instant;

use slug_workspace_v2::NormalizedAbsolutePath;

use super::*;
use crate::runtime::dice::source_service::SourceServiceLimits;

pub(super) fn scope() -> Arc<SourceServiceScope> {
    let deadline = Instant::now() + Duration::from_secs(5);
    SourceServiceScope::new_for_test(
        NormalizedAbsolutePath::new("/physical-root-test").unwrap(),
        deadline,
        deadline + Duration::from_secs(1),
        SourceServiceLimits::default(),
    )
    .unwrap()
}

pub(super) fn resources() -> Arc<RepositoryRootResources> {
    RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(8 * 1024 * 1024, 16, 4 * ARCHIVE_BYTES).unwrap(),
    )
    .unwrap()
}

#[test]
fn installed_workspace_allocation_preserves_the_first_site_and_exact_limit() {
    use crate::runtime::dice::source_service::InstalledCommandClock;
    use crate::runtime::dice::source_service::SourceWorkBudget;
    use crate::runtime::repository_process_wire::RunMode;

    let bank = resources();
    let installed = SourceServiceScope::new_installed_command(
        NormalizedAbsolutePath::new("/trusted-workspace-allocation").unwrap(),
        SourceServiceLimits::default(),
        SourceWorkBudget::staged_cquery_qualification(),
        bank.clone(),
        InstalledCommandClock::BootstrapConfiguredGraph,
    )
    .unwrap();
    let used = bank.snapshot().retained_bytes as u64;
    let limit = 8 * 1024 * 1024;
    let requested = limit - used + 1;
    let refusal = || bank.reserve(requested as usize, 0, 0).unwrap_err();
    let unlabelled =
        refusal().at_workspace_allocation(&scope(), WorkspaceAllocationPhase::CompletionScratch);
    assert!(
        matches!(unlabelled, PhysicalRootError::ResourceLimit { bank: NativeResourceBank::RetainedBytes, used: actual_used, requested: actual_request, limit: actual_limit } if (actual_used, actual_request, actual_limit) == (used, requested, limit))
    );
    let input = ArchiveSeedInput {
        format: ArchiveSeedFormat::ReplayPacked,
        sha256: [0xa5; 32],
        ordinal: 0,
    };
    let labelled = refusal()
        .at_workspace_allocation(&installed, WorkspaceAllocationPhase::CompletionScratch)
        .at_workspace_allocation(&installed, WorkspaceAllocationPhase::SnapshotCapture)
        .at_archive_seed_input(input);
    assert!(labelled.is_resource());
    assert!(
        matches!(labelled, PhysicalRootError::ResourceLimitAt { phase: WorkspaceAllocationPhase::CompletionScratch, bank: NativeResourceBank::RetainedBytes, used: actual_used, requested: actual_request, limit: actual_limit, archive_input: None } if (actual_used, actual_request, actual_limit) == (used, requested, limit))
    );
    for phase in [
        WorkspaceAllocationPhase::ProcessTemporary(RunMode::InitializeSelectedRuntime),
        WorkspaceAllocationPhase::ArchiveProjectionDecode,
    ] {
        let reported = refusal()
            .at_workspace_allocation(&installed, phase)
            .at_archive_seed_input(input);
        assert!(reported.is_resource());
        assert!(
            matches!(reported, PhysicalRootError::ResourceLimitAt { phase: actual_phase, bank: NativeResourceBank::RetainedBytes, used: actual_used, requested: actual_request, limit: actual_limit, archive_input: Some(_) } if (actual_phase, actual_used, actual_request, actual_limit) == (phase, used, requested, limit))
        );
        assert!(format!("{reported:?}").contains(&format!(
            "archive_input: Some(replay_packed archive_ordinal=0 sha256={})",
            "a5".repeat(32),
        )));
    }
    assert!(matches!(
        PhysicalRootError::SourceService(SourceServiceError::WorkDeadline)
            .at_workspace_allocation(&installed, WorkspaceAllocationPhase::SemanticWorking),
        PhysicalRootError::SourceService(SourceServiceError::WorkDeadline)
    ));
    assert_eq!(bank.snapshot().retained_bytes as u64, used);
}

#[test]
fn resource_policy_and_bank_control_require_positive_exact_credits() {
    for (bytes, fds, backing) in [
        (0, 1, 1),
        (1, 0, 1),
        (1, 4097, 1),
        (1, 1, 0),
        (usize::MAX, 1, 1),
    ] {
        assert!(matches!(
            RepositoryRootResourceLimits::new(bytes, fds, backing),
            Err(PhysicalRootError::Resource)
        ));
    }
    let control = arc_bytes::<RepositoryRootResources>().unwrap() + 64;
    assert!(matches!(
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(control - 1, 1, 1).unwrap()),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used: 0,
            requested,
            limit,
        }) if requested == control as u64 && limit == (control - 1) as u64
    ));
    let bank =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(control, 1, 1).unwrap())
            .unwrap();
    assert_eq!(bank.snapshot().retained_bytes, control);
    assert!(matches!(
        bank.reserve(1, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested: 1,
            limit,
        }) if used == control as u64 && limit == used
    ));
    assert_eq!(bank.snapshot().retained_bytes, control);
    assert_eq!(bank.snapshot().native_fds, 0);
    assert_eq!(bank.snapshot().backing_bytes, 0);
}

#[test]
fn resource_reservation_checks_all_domains_atomically_and_releases_on_last_owner() {
    let control = arc_bytes::<RepositoryRootResources>().unwrap() + 64;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(control + 8, 2, 16).unwrap(),
    )
    .unwrap();
    let first = bank.reserve(4, 1, 8).unwrap();
    assert_eq!(bank.snapshot().retained_bytes, control + 4);
    assert_eq!(bank.snapshot().native_fds, 1);
    assert_eq!(bank.snapshot().backing_bytes, 8);
    // Failure in each domain must roll back the earlier byte reservation and
    // leave the other counters unchanged; exact admission remains available.
    for (bytes, fds, backing, expected) in [
        (
            5,
            0,
            0,
            (
                NativeResourceBank::RetainedBytes,
                (control + 4) as u64,
                5,
                (control + 8) as u64,
            ),
        ),
        (4, 2, 0, (NativeResourceBank::NativeDescriptors, 1, 2, 2)),
        (4, 1, 9, (NativeResourceBank::BackingBytes, 8, 9, 16)),
        (
            0,
            usize::MAX,
            u64::MAX,
            (
                NativeResourceBank::NativeDescriptors,
                1,
                usize::MAX as u64,
                2,
            ),
        ),
    ] {
        assert!(matches!(
            bank.reserve(bytes, fds, backing),
            Err(PhysicalRootError::ResourceLimit { bank, used, requested, limit })
                if (bank, used, requested, limit) == expected
        ));
        let state = bank.snapshot();
        assert_eq!(
            (state.retained_bytes, state.native_fds, state.backing_bytes),
            (control + 4, 1, 8)
        );
    }
    let exact = bank.reserve(4, 1, 8).unwrap();
    let state = bank.snapshot();
    assert_eq!(
        (state.retained_bytes, state.native_fds, state.backing_bytes),
        (control + 8, 2, 16)
    );
    assert_eq!(
        (
            state.peak_retained_bytes,
            state.peak_native_fds,
            state.peak_backing_bytes
        ),
        (control + 8, 2, 16)
    );
    drop(first);
    assert_eq!(
        (
            bank.snapshot().retained_bytes,
            bank.snapshot().native_fds,
            bank.snapshot().backing_bytes
        ),
        (control + 4, 1, 8)
    );
    let weak = Arc::downgrade(&bank);
    drop(bank);
    assert!(weak.upgrade().is_some());
    drop(exact);
    assert!(weak.upgrade().is_none());
}

#[test]
fn ordinary_host_directories_and_regular_files_cannot_become_physical_roots() {
    let fixture = tempfile::tempdir().unwrap();
    let directory = File::open(fixture.path()).unwrap();
    let path = fixture.path().join("body");
    std::fs::write(&path, b"host").unwrap();
    for mode in [
        RepositoryWorkspaceMode::Archive,
        RepositoryWorkspaceMode::Process,
    ] {
        assert!(matches!(
            backing_identity(&directory, mode),
            Err(PhysicalRootError::RootIdentity) | Err(PhysicalRootError::Backing)
        ));
        assert!(matches!(
            backing_identity(&File::open(&path).unwrap(), mode),
            Err(PhysicalRootError::RootIdentity)
        ));
    }
}

#[test]
fn scope_refusal_precedes_inactive_authority_and_allocations() {
    let owner = scope();
    assert!(matches!(
        check(&owner, &|| false),
        Err(PhysicalRootError::Inactive)
    ));
    assert_eq!(owner.snapshot().source_attempts, 0);
    assert_eq!(owner.snapshot().live_buffer_bytes, 0);
    owner.cancel();
    assert!(matches!(
        check(&owner, &|| false),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::Cancelled
        ))
    ));
    assert_eq!(owner.snapshot().source_attempts, 0);
    assert_eq!(owner.snapshot().live_buffer_bytes, 0);
}

#[test]
fn shared_backing_clones_hold_one_allowance_and_control_until_last_release() {
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(1024 * 1024, 4, PROCESS_BYTES).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let backing = RepositoryRootBacking::new(&bank, RepositoryWorkspaceMode::Process).unwrap();
    let retained = bank.snapshot().retained_bytes;
    assert!(retained > baseline);
    assert_eq!(bank.snapshot().backing_bytes, PROCESS_BYTES);
    let clone = backing.clone();
    assert!(Arc::ptr_eq(&backing, &clone));
    assert_eq!(bank.snapshot().retained_bytes, retained);
    assert_eq!(bank.snapshot().backing_bytes, PROCESS_BYTES);
    assert!(matches!(
        RepositoryRootBacking::new(&bank, RepositoryWorkspaceMode::Process),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::BackingBytes,
            used: PROCESS_BYTES,
            requested: PROCESS_BYTES,
            ..
        })
    ));
    drop(backing);
    assert_eq!(bank.snapshot().backing_bytes, PROCESS_BYTES);
    drop(clone);
    assert_eq!(
        (
            bank.snapshot().retained_bytes,
            bank.snapshot().native_fds,
            bank.snapshot().backing_bytes
        ),
        (baseline, 0, 0)
    );
}

#[test]
fn shared_backing_rejects_foreign_bank_and_mode_without_lending_quota() {
    let selected = resources();
    let foreign = resources();
    let selected_base = selected.snapshot().retained_bytes;
    let foreign_base = foreign.snapshot().retained_bytes;
    let backing = RepositoryRootBacking::new(&selected, RepositoryWorkspaceMode::Process).unwrap();
    assert!(
        backing
            .matches(&selected, RepositoryWorkspaceMode::Process)
            .is_ok()
    );
    assert!(matches!(
        backing.matches(&foreign, RepositoryWorkspaceMode::Process),
        Err(PhysicalRootError::Backing)
    ));
    assert!(matches!(
        backing.matches(&selected, RepositoryWorkspaceMode::Archive),
        Err(PhysicalRootError::Backing)
    ));
    assert_eq!(foreign.snapshot().retained_bytes, foreign_base);
    assert_eq!(foreign.snapshot().backing_bytes, 0);
    drop(backing);
    assert_eq!(
        (
            selected.snapshot().retained_bytes,
            selected.snapshot().backing_bytes
        ),
        (selected_base, 0)
    );
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn command_scope_refuses_foreign_native_bank_before_control_admission() {
    let selected = resources();
    let foreign = resources();
    let deadline = Instant::now() + Duration::from_secs(5);
    let workspace = NormalizedAbsolutePath::new("/command-bank-test").unwrap();
    let scope = SourceServiceScope::new_command(
        workspace.clone(),
        deadline,
        deadline + Duration::from_secs(1),
        SourceServiceLimits::default(),
        selected.clone(),
    )
    .unwrap();
    let before = foreign.snapshot();
    let limits =
        slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(128, 16 << 20, ARCHIVE_BYTES)
            .unwrap();
    assert!(matches!(
        RepositoryWorkspaceCommand::new(
            workspace.clone(),
            1,
            limits,
            foreign.clone(),
            scope.clone(),
            &|| true
        ),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope
        ))
    ));
    // The builder uses the same pre-IO bank check, before backing admission.
    assert!(matches!(
        check_bank(&scope, &foreign),
        Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope
        ))
    ));
    let after = foreign.snapshot();
    assert_eq!(after.retained_bytes, before.retained_bytes);
    assert_eq!(after.peak_retained_bytes, before.peak_retained_bytes);
    assert_eq!(after.native_fds, 0);
    assert_eq!(after.backing_bytes, 0);
    scope.check().unwrap();
    let command = RepositoryWorkspaceCommand::new(
        workspace,
        1,
        limits,
        selected.clone(),
        scope.clone(),
        &|| true,
    )
    .unwrap();
    drop(command);
    drop(scope);
    assert_eq!(
        selected.snapshot().retained_bytes,
        foreign.snapshot().retained_bytes
    );
}
