//! One optional confined checkout observation. Native FD custody is local to
//! the observation and never attached to the DICE epoch.
use std::fs::OpenOptions;
use std::os::unix::fs::FileExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Component;
use std::path::PathBuf;
use std::sync::Arc;

use nix::sys::stat::fstat;
use slug_workspace_v2::PathLstat;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;

use super::*;
use crate::runtime::dice::source_service::SourceBufferReservation;
use crate::runtime::dice::source_service::SourceServiceScope;
use crate::runtime::path_observation::rooted::lstat_value;
use crate::runtime::repository_root_io::unchanged;

const MAX_COMPONENTS: usize = 32;
const MAX_FILE_BYTES: usize = 256 * 1024;
const PATH_BYTES: usize = libc::PATH_MAX as usize;

pub(in crate::runtime) fn observe_confined_checkout_file(
    workspace: &NormalizedAbsolutePath,
    path: &NormalizedAbsolutePath,
    prior: &PathObservationEpoch,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Option<(PathLstat, Arc<[u8]>, SourceBufferReservation)> {
    observe(workspace, path, prior, scope, active, || {})
}

fn observe(
    workspace: &NormalizedAbsolutePath,
    path: &NormalizedAbsolutePath,
    prior: &PathObservationEpoch,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    before_recheck: impl FnOnce(),
) -> Option<(PathLstat, Arc<[u8]>, SourceBufferReservation)> {
    let live = || active() && scope.check().is_ok();
    let relative = path.as_path().strip_prefix(workspace.as_path()).ok()?;
    if scope.workspace() != workspace
        || path.as_path().as_os_str().len() >= PATH_BYTES
        || relative.as_os_str().is_empty()
        || !live()
    {
        return None;
    }
    // Current/next directory FDs, original root/leaf and readable FD, plus
    // current root/leaf during the second walk. Keep all until validation ends.
    let _control = scope
        .command_resources()?
        .reserve_optional(4 * PATH_BYTES + 2048, 8, 0)
        .ok()?;
    if !live() {
        return None;
    }
    let root = checked_root(workspace, prior)?;
    let leaf = checked_leaf(&root, workspace, relative, prior, &live)?;
    let before = fstat(&leaf).ok()?;
    let projected = lstat_value(&before);
    let size = usize::try_from(projected.size()).ok()?;
    if projected.kind() != slug_workspace_v2::PathNodeKind::RegularFile
        || size > MAX_FILE_BYTES
        || !live()
    {
        return None;
    }
    // The ordinary raw Host lane has no archive work debit. Pay both the
    // temporary Vec and result Arc while they can coexist, without poisoning.
    let buffer = scope
        .try_reserve_buffer(size.checked_mul(2)?.checked_add(64)?)
        .ok()?;
    // Reopen only the already pinned regular inode, never the untrusted name.
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(format!("/proc/self/fd/{}", leaf.as_raw_fd()))
        .ok()?;
    if !unchanged(&before, &fstat(&input).ok()?) {
        return None;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).ok()?;
    if bytes.capacity() != size {
        return None;
    }
    bytes.resize(size, 0);
    let mut offset = 0;
    while offset < size {
        if !live() {
            return None;
        }
        let end = size.min(offset + 64 * 1024);
        match input.read_at(&mut bytes[offset..end], offset as u64) {
            Ok(0) => return None,
            Ok(count) => offset += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    if !live() || input.read_at(&mut [0], size as u64).ok()? != 0 {
        return None;
    }
    before_recheck();
    if !live() {
        return None;
    }
    let named_root = checked_root(workspace, prior)?;
    let named_leaf = checked_leaf(&named_root, workspace, relative, prior, &live)?;
    if !unchanged(&before, &fstat(&input).ok()?)
        || !unchanged(&before, &fstat(&named_leaf).ok()?)
        || !same_open_directory(&root, &named_root)
        || !live()
    {
        return None;
    }
    let bytes = Arc::<[u8]>::from(bytes);
    live().then_some((projected, bytes, buffer))
}

fn expected(
    path: &NormalizedAbsolutePath,
    prior: &PathObservationEpoch,
) -> Option<DirectoryTraversalWitness> {
    let demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        path.clone(),
        PathObservationOperation::DirectoryTraversal,
    );
    match prior.get(&demand)?.as_ref() {
        PathObservationResult::DirectoryTraversal(PathOperationResult::Present(
            DirectoryTraversalObservation::Directory(witness),
        )) => Some(*witness),
        _ => None,
    }
}

fn checked_root(
    workspace: &NormalizedAbsolutePath,
    prior: &PathObservationEpoch,
) -> Option<OwnedFd> {
    let expected = expected(workspace, prior)?;
    let root = open_directory(workspace.as_path())?;
    (witness_open(&root)? == expected).then_some(root)
}

fn checked_leaf(
    root: &OwnedFd,
    workspace: &NormalizedAbsolutePath,
    relative: &Path,
    prior: &PathObservationEpoch,
    live: &dyn Fn() -> bool,
) -> Option<OwnedFd> {
    let mut components = relative.components().peekable();
    let mut path = PathBuf::new();
    let path_bytes = workspace
        .as_path()
        .as_os_str()
        .len()
        .checked_add(1)?
        .checked_add(relative.as_os_str().len())?;
    path.try_reserve_exact(path_bytes).ok()?;
    if path.capacity() > PATH_BYTES {
        return None;
    }
    path.push(workspace.as_path());
    let mut parent = None;
    for _ in 0..MAX_COMPONENTS {
        let Component::Normal(name) = components.next()? else {
            return None;
        };
        if !live() {
            return None;
        }
        if components.peek().is_none() {
            let fd = pin_beneath(parent.as_ref().unwrap_or(root), Path::new(name), false)?;
            // An opened parent may be reparented. Resolve the entire name again
            // from the pinned workspace, and only read the same confined inode.
            if !live() {
                return None;
            }
            let named = pin_beneath(root, relative, false)?;
            return unchanged(&fstat(&fd).ok()?, &fstat(&named).ok()?).then_some(named);
        }
        path.push(name);
        let prefix = path.strip_prefix(workspace.as_path()).ok()?;
        let fd = pin_beneath(root, prefix, true)?;
        let normalized = NormalizedAbsolutePath::new(path.clone()).ok()?;
        if witness_open(&fd)? != expected(&normalized, prior)? {
            return None;
        }
        parent = Some(fd);
    }
    None
}

fn pin_beneath(directory: &OwnedFd, path: &Path, expect_directory: bool) -> Option<OwnedFd> {
    let mut flags = OFlag::O_PATH | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW;
    if expect_directory {
        flags |= OFlag::O_DIRECTORY;
    }
    openat2(
        directory,
        path,
        OpenHow::new().flags(flags).resolve(
            ResolveFlag::RESOLVE_BENEATH
                | ResolveFlag::RESOLVE_NO_SYMLINKS
                | ResolveFlag::RESOLVE_NO_XDEV,
        ),
    )
    .ok()
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires Linux openat2 and unique statx mount IDs"]
async fn checkout_leaf_pins_exact_route_and_rejects_same_size_replacement() {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::Duration;
    use std::time::Instant;

    use dice::DetectCycles;
    use dice::Dice;
    use slug_bzlmod_v2::RootPackagePolicyInputs;
    use slug_bzlmod_v2::RootPackageSourceObservationKey;
    use slug_bzlmod_v2::SourcePreparationOutcome;
    use slug_bzlmod_v2::inject_root_package_policy_inputs;
    use slug_identity_v2::PackagePath;
    use slug_workspace_v2::DirectoryTraversalCapability;
    use slug_workspace_v2::inject_path_observation_inputs;

    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;

    let temporary = tempfile::tempdir().unwrap();
    let checkout = temporary.path().canonicalize().unwrap();
    let package = checkout.join("pkg").join("nested");
    fs::create_dir_all(&package).unwrap();
    let file = package.join("BUILD.bazel");
    fs::write(&file, b"old").unwrap();
    let workspace = NormalizedAbsolutePath::new(checkout.clone()).unwrap();
    let path = NormalizedAbsolutePath::new(file.clone()).unwrap();
    let prior = PathObservationEpoch::new(package.ancestors().map(|parent| {
        let path = NormalizedAbsolutePath::new(parent).unwrap();
        let result = super::observe(&path);
        assert!(matches!(
            result,
            PathOperationResult::Present(DirectoryTraversalObservation::Directory(_))
        ));
        (
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                path,
                PathObservationOperation::DirectoryTraversal,
            ),
            PathObservationResult::DirectoryTraversal(result),
        )
    }))
    .unwrap();
    let bank =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(1 << 20, 12, 1).unwrap())
            .unwrap();
    let now = Instant::now();
    let scoped = |workspace| {
        SourceServiceScope::new_command(
            workspace,
            now + Duration::from_secs(25),
            now + Duration::from_secs(28),
            SourceServiceLimits::default(),
            bank.clone(),
        )
        .unwrap()
    };
    let scope = scoped(workspace.clone());
    let host = |path, operation| {
        PathObservationDemand::new(PathObservationNamespace::Host, path, operation)
    };
    let metadata = host(path.clone(), PathObservationOperation::Lstat);
    let content = host(path.clone(), PathObservationOperation::FileBytes);
    let control_files =
        PathObservationEpoch::new(["REPO.bazel", ".bazelignore"].into_iter().map(|name| {
            let path = NormalizedAbsolutePath::new(checkout.join(name)).unwrap();
            let stat = super::super::unix_lstat(&path);
            assert!(matches!(stat, PathOperationResult::Missing));
            (
                host(path, PathObservationOperation::Lstat),
                PathObservationResult::Lstat(stat),
            )
        }))
        .unwrap();
    let initial_epoch = prior.try_union(&control_files).unwrap();
    let mut builder = Dice::builder();
    builder.set(DirectoryTraversalCapability::new());
    let dice = builder.build(DetectCycles::Enabled);
    let mut updater = dice.updater();
    inject_root_package_policy_inputs(
        &mut updater,
        RootPackagePolicyInputs::new(
            workspace.clone(),
            vec![workspace.clone()],
            [] as [&str; 0],
            None,
            Some("warning"),
        )
        .unwrap(),
    )
    .unwrap();
    inject_path_observation_inputs(
        &mut updater,
        &initial_epoch,
        [metadata.clone(), content.clone()],
    )
    .unwrap();
    let mut tx = updater.commit().await;
    let source = RootPackageSourceObservationKey::for_build(
        workspace.clone(),
        PackagePath::parse("pkg/nested").unwrap(),
    );
    let SourcePreparationOutcome::Need(need) = tx.compute(&source).await.unwrap() else {
        panic!("a root BUILD source requires its preferred marker");
    };
    let pending = need.only_path_observations().unwrap();
    assert_eq!(pending.demands(), std::slice::from_ref(&metadata));
    let marker = pending.file_read().expect("selected checkout BUILD intent");
    assert_eq!(marker.checkout_file_root(), Some(&workspace));
    assert_eq!(marker.logical_path(), &path);
    assert_eq!(
        marker.terminal_operation(),
        Some(PathObservationOperation::FileBytes)
    );

    let before = bank.snapshot();
    let initial = scope.snapshot();
    let (stat, bytes, body) = observe_confined_checkout_file(
        marker.checkout_file_root().unwrap(),
        marker.logical_path(),
        &initial_epoch,
        &scope,
        &|| true,
    )
    .unwrap();
    let pair = PathObservationEpoch::new([
        (
            metadata.clone(),
            PathObservationResult::Lstat(PathOperationResult::Present(stat)),
        ),
        (
            content.clone(),
            PathObservationResult::FileBytes(PathOperationResult::Present(bytes.clone())),
        ),
    ])
    .unwrap();
    let selected_epoch = initial_epoch.try_union(&pair).unwrap();
    let mut updater = tx.into_updater();
    inject_path_observation_inputs(
        &mut updater,
        &selected_epoch,
        [metadata.clone(), content.clone()],
    )
    .unwrap();
    let SourcePreparationOutcome::Complete(Ok(selected)) =
        updater.commit().await.compute(&source).await.unwrap()
    else {
        panic!("one physical pair completes the selected root BUILD source");
    };
    let loaded = selected.result().as_ref().unwrap();
    assert_eq!(loaded.logical_path(), &path);
    assert!(Arc::ptr_eq(loaded.bytes(), &bytes));
    for demand in [&metadata, &content] {
        assert!(Arc::ptr_eq(
            selected.observations().get(demand).unwrap(),
            pair.get(demand).unwrap()
        ));
    }
    drop(selected);
    drop(selected_epoch);
    drop(pair);
    dice.wait_for_idle().await;
    drop(dice);
    // The graph drops its final value asynchronously. Keep the body credit
    // until its exact bytes are released by all loaded-source owners.
    tokio::time::timeout(Duration::from_secs(1), async {
        while Arc::strong_count(&bytes) > 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the retired graph releases the selected BUILD bytes");
    assert_eq!(stat.size(), 3);
    assert_eq!(
        stat,
        match super::super::unix_lstat(&path) {
            PathOperationResult::Present(stat) => stat,
            _ => panic!("ordinary source stat"),
        }
    );
    assert_eq!(bytes.as_ref(), b"old");
    assert_eq!(scope.snapshot().source_attempts, initial.source_attempts);
    assert_eq!(scope.snapshot().decoded_bytes, initial.decoded_bytes);
    drop(bytes);
    drop(body);
    assert_eq!(bank.snapshot().retained_bytes, before.retained_bytes);
    assert_eq!(bank.snapshot().native_fds, before.native_fds);

    let foreign = scoped(NormalizedAbsolutePath::new(checkout.join("pkg")).unwrap());
    assert!(
        observe_confined_checkout_file(&workspace, &path, &prior, &foreign, &|| true).is_none()
    );
    drop(foreign);
    assert!(observe_confined_checkout_file(&workspace, &path, &prior, &scope, &|| false).is_none());

    // Failure of this selected physical read never consults the later marker.
    fs::write(package.join("BUILD"), b"fallback must wait").unwrap();
    fs::remove_file(&file).unwrap();
    assert!(
        observe_confined_checkout_file(&workspace, marker.logical_path(), &prior, &scope, &|| true)
            .is_none()
    );
    fs::create_dir(&file).unwrap();
    assert!(
        observe_confined_checkout_file(&workspace, marker.logical_path(), &prior, &scope, &|| true)
            .is_none()
    );
    fs::remove_dir(&file).unwrap();
    fs::write(&file, b"old").unwrap();

    // An unrelated absolute alias is never opened as data.
    let link = package.join("link");
    symlink("/dev/null", &link).unwrap();
    assert!(
        observe_confined_checkout_file(
            &workspace,
            &NormalizedAbsolutePath::new(link).unwrap(),
            &prior,
            &scope,
            &|| true
        )
        .is_none()
    );
    assert!(
        observe(&workspace, &path, &prior, &scope, &|| true, || {
            let next = package.join("new");
            fs::write(&next, b"new").unwrap();
            fs::rename(next, &file).unwrap();
        })
        .is_none()
    );

    let denied = bank
        .reserve_optional((1 << 20) - bank.snapshot().retained_bytes - 1, 0, 0)
        .unwrap();
    assert!(observe_confined_checkout_file(&workspace, &path, &prior, &scope, &|| true).is_none());
    assert!(scope.check().is_ok());
    drop(denied);
    assert_eq!(
        observe_confined_checkout_file(&workspace, &path, &prior, &scope, &|| true)
            .unwrap()
            .1
            .as_ref(),
        b"new"
    );

    let cancelled = scoped(workspace.clone());
    cancelled.cancel();
    assert!(
        observe_confined_checkout_file(&workspace, &path, &prior, &cancelled, &|| true).is_none()
    );
    drop(cancelled);

    let moved = checkout.join("moved");
    fs::rename(&package, moved).unwrap();
    fs::create_dir(&package).unwrap();
    fs::write(&file, b"end").unwrap();
    assert!(observe_confined_checkout_file(&workspace, &path, &prior, &scope, &|| true).is_none());
}
