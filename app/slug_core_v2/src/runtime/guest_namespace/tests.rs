//! Genuine sources -> normal facts -> same restored private descriptor view.
use std::cell::Cell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::time::Duration;
use std::time::Instant;

use selected_tool_source::tests::Fixture;
use selected_tool_source::tests::discover_owner;
use selected_tool_source::tests::literal;
use selected_tool_source::tests::scratch_program;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use selected_tool_source::tests::scratch_program_bytes;
use selected_tool_source::tests::wire;
use sha2::Digest;
use slug_bzlmod_v2::GuestNamespaceLimits;
use slug_bzlmod_v2::RawGuestNamespacePolicyKey;
use slug_bzlmod_v2::RuntimeSourceDeclarationInput;
use slug_bzlmod_v2::RuntimeSourceDeclarationPolicy;
use slug_bzlmod_v2::RuntimeSourceLimits;
use slug_bzlmod_v2::RuntimeSourceSelectorInput;
use slug_bzlmod_v2::SelectedToolOperand;
use slug_bzlmod_v2::SelectedToolRole;
use slug_bzlmod_v2::SelectedToolSourcesPolicy;
use slug_loading_v2::GuestLookupError;
use slug_loading_v2::GuestNamespaceOperation;
use slug_loading_v2::RuntimeSourceProfileKey;
use slug_loading_v2::SelectedExtensionToolSourceRequestsKey;
use slug_workspace_v2::ElfMetadataPolicy;
use slug_workspace_v2::ImageChargedPath;

use super::reader::ViewError;
use super::*;

fn guest(epoch: u32) -> GuestNamespacePolicy {
    GuestNamespacePolicy::new(
        1001,
        1002,
        1001,
        1002,
        9,
        7,
        epoch,
        0o755,
        GuestNamespaceLimits::default(),
    )
    .unwrap()
}
fn host_policy(f: &Fixture, host: &Path) -> RuntimeSourceDeclarationPolicy {
    let budget = f.runtime.image_resources.descriptor_budget();
    let workspace = ImageChargedPath::pin_existing(
        f.runtime.repository_materializer.workspace().dupe(),
        budget,
    )
    .unwrap();
    RuntimeSourceDeclarationPolicy::new(
        &workspace,
        &[RuntimeSourceDeclarationInput {
            source: RuntimeSourceSelectorInput::ExplicitHostDirectory {
                anchor: host.to_str().unwrap(),
            },
            guest_mapping: slug_bzlmod_v2::RuntimeSourceGuestMappingInput::ExplicitPrefix(
                "/external",
            ),
        }],
        RuntimeSourceLimits::default(),
        budget,
    )
    .unwrap()
}
fn key(f: &Fixture) -> SelectedGuestNamespaceFactsKey {
    SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
        selected_tool_source::tests::key(f).requests_key().clone(),
    ))
}
fn prepare(
    f: &Fixture,
    p: &RuntimeSourceDeclarationPolicy,
    g: GuestNamespacePolicy,
) -> PreparedGuestNamespaceViewLease {
    f.runtime
        .prepare_selected_guest_namespace_view(key(f), Some(p.dupe()), Some(g))
        .unwrap()
}
pub(in crate::runtime::dice) fn read(
    view: &PreparedGuestNamespaceViewLease,
    path: &str,
) -> Vec<u8> {
    let mut bytes = Vec::new();
    view.read_regular(
        path,
        &mut |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        },
        &|| true,
    )
    .unwrap();
    bytes
}
fn known(
    view: &PreparedGuestNamespaceViewLease,
    path: &str,
    op: GuestNamespaceOperation,
    error: GuestLookupError,
) {
    assert!(matches!(view.lookup(path,op),Err(ViewError::Lookup(actual)) if actual==error));
    assert!(view.is_valid());
}
fn retire(
    payload: &slug_bzlmod_v2::SelectedScratchPayloadBudget,
    budget: &slug_workspace_v2::ImageDescriptorBudget,
) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while (payload.used_bytes() != 0 || budget.used_bytes() != 0) && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(payload.used_bytes(), 0);
    assert_eq!(budget.used_bytes(), 0);
}

fn host_leaf_policy(
    runtime: &WorkspaceRuntime,
    files: &[&Path],
    aliases: &[&Path],
    missing: &[&Path],
) -> RuntimeSourceDeclarationPolicy {
    let budget = runtime.image_resources.descriptor_budget();
    let workspace =
        ImageChargedPath::pin_existing(runtime.repository_materializer.workspace().dupe(), budget)
            .unwrap();
    let declarations: Vec<_> = files
        .iter()
        .map(|path| RuntimeSourceSelectorInput::ExplicitHostFile {
            path: path.to_str().unwrap(),
        })
        .chain(
            aliases
                .iter()
                .map(|path| RuntimeSourceSelectorInput::ExplicitHostAlias {
                    path: path.to_str().unwrap(),
                }),
        )
        .chain(
            missing
                .iter()
                .map(|path| RuntimeSourceSelectorInput::ExplicitHostMissing {
                    path: path.to_str().unwrap(),
                }),
        )
        .map(|source| RuntimeSourceDeclarationInput {
            source,
            guest_mapping: slug_bzlmod_v2::RuntimeSourceGuestMappingInput::OriginalSource,
        })
        .collect();
    RuntimeSourceDeclarationPolicy::new(
        &workspace,
        &declarations,
        RuntimeSourceLimits::default(),
        budget,
    )
    .unwrap()
}

fn add_host_library(
    library: &Path,
    files: &mut Vec<std::path::PathBuf>,
    aliases: &mut Vec<std::path::PathBuf>,
) {
    let metadata = fs::symlink_metadata(library).unwrap();
    if metadata.is_symlink() {
        let target = fs::read_link(library).unwrap();
        assert_eq!(target.parent(), Some(Path::new("")));
        let target = library.with_file_name(target);
        assert!(fs::symlink_metadata(&target).unwrap().is_file());
        files.push(target);
        aliases.push(library.to_owned());
    } else {
        assert!(metadata.is_file());
        files.push(library.to_owned());
    }
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn runtime_projection_requires_the_complete_unchanged_lower() {
    use crate::runtime::repository_physical_root::PhysicalRootError;

    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    let first = host.path().join("first");
    let second = host.path().join("second");
    let added = host.path().join("added");
    let alias = host.path().join("alias");
    for file in [&first, &second, &added] {
        fs::write(file, b"A").unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
    }
    symlink("first", &alias).unwrap();
    let lower_policy = host_leaf_policy(&f.runtime, &[&first, &second], &[&alias], &[]);
    let lower = prepare(&f, &lower_policy, guest(7));
    let added_policy = host_leaf_policy(&f.runtime, &[&first, &second, &added], &[&alias], &[]);
    let extended = prepare(&f, &added_policy, guest(7));
    assert!(extended.extends_runtime(lower.facts(), &|| true).unwrap());
    assert!(!lower.extends_runtime(extended.facts(), &|| true).unwrap());
    assert!(matches!(
        extended.extends_runtime(lower.facts(), &|| false),
        Err(PhysicalRootError::Snapshot)
    ));
    drop(extended);

    let differs = || {
        let current = prepare(&f, &lower_policy, guest(7));
        assert!(!current.extends_runtime(lower.facts(), &|| true).unwrap());
    };
    fs::set_permissions(&first, fs::Permissions::from_mode(0o755)).unwrap();
    differs();
    fs::set_permissions(&first, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&first, b"B").unwrap();
    differs();
    fs::write(&first, b"A").unwrap();
    fs::remove_file(&alias).unwrap();
    symlink("second", &alias).unwrap();
    differs();
    f.restored();
}

#[test]
fn exact_host_runtime_file_keeps_sparse_parent_and_retained_a_b_a() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    let source = host.path().join("loader");
    let sibling = host.path().join("undeclared");
    fs::File::create(&sibling)
        .unwrap()
        .set_len(8 << 30)
        .unwrap();
    let policy = host_leaf_policy(&f.runtime, &[&source], &[], &[]);
    let mut views = Vec::new();
    for (expected, mode) in [(b'A', 0o755), (b'B', 0o644), (b'A', 0o755)] {
        fs::write(&source, [expected]).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(mode)).unwrap();
        let view = prepare(&f, &policy, guest(7));
        let image = view.facts().profile().images().next().unwrap();
        assert!(image.is_regular_file_root());
        assert_eq!(image.anchor_root().as_path(), host.path());
        assert_eq!(image.entries().len(), 1);
        assert_eq!(image.entries()[0].mode(), mode);
        assert_eq!(image.total_file_bytes(), 1);
        for demand in image.observations().observations().keys() {
            let slug_workspace_v2::PathObservationOperation::InputImage(request) =
                demand.operation()
            else {
                unreachable!();
            };
            match request.operation() {
                slug_workspace_v2::ImageObservationOperation::Lstat => {
                    assert!(
                        demand.path().as_path() == source || demand.path().as_path() == host.path()
                    );
                }
                slug_workspace_v2::ImageObservationOperation::BoundedDigest { .. } => {
                    assert_eq!(demand.path().as_path(), source);
                }
                other => panic!("exact file requested {other:?}"),
            }
        }
        assert_eq!(read(&view, source.to_str().unwrap()), [expected]);
        assert!(
            view.sources().with_image_root(0, |_, _| ()).is_none(),
            "the backing directory contains an internal file, not a guest tree"
        );
        f.restored();
        views.push(view);
    }
    let [a, b, restored] = views.as_slice() else {
        unreachable!();
    };
    assert_eq!(read(a, source.to_str().unwrap()), b"A");
    assert_eq!(read(b, source.to_str().unwrap()), b"B");
    assert_eq!(read(restored, source.to_str().unwrap()), b"A");
    assert!(matches!(
        a.list_directory(host.path().to_str().unwrap()),
        Err(ViewError::Lookup(GuestLookupError::Unowned))
    ));
    assert!(matches!(
        b.lookup(sibling.to_str().unwrap(), GuestNamespaceOperation::Stat),
        Err(ViewError::Lookup(GuestLookupError::Unowned))
    ));

    fs::remove_file(&source).unwrap();
    symlink(&sibling, &source).unwrap();
    assert!(
        f.runtime
            .prepare_selected_guest_namespace_view(key(&f), Some(policy.dupe()), Some(guest(7)))
            .is_err()
    );
    f.restored();
    fs::remove_file(&source).unwrap();
    fs::create_dir(&source).unwrap();
    assert!(
        f.runtime
            .prepare_selected_guest_namespace_view(key(&f), Some(policy), Some(guest(7)))
            .is_err()
    );
    f.restored();
    assert_eq!(read(restored, source.to_str().unwrap()), b"A");
    drop(views);
    assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
}

#[test]
fn exact_host_runtime_alias_preserves_literal_and_parent_traversal() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    let first = host.path().join("a");
    let second = host.path().join("b");
    for (directory, bytes) in [(&first, b"A"), (&second, b"B")] {
        fs::create_dir_all(directory.join("nested")).unwrap();
        fs::write(directory.join("nested/member"), b"certified").unwrap();
        fs::write(directory.join("loader"), bytes).unwrap();
    }
    fs::write(host.path().join("loader"), b"undeclared sibling").unwrap();
    let branch = host.path().join("branch");
    let chain = host.path().join("chain");
    symlink("branch", &chain).unwrap();
    let policy = host_leaf_policy(
        &f.runtime,
        &[
            &first.join("loader"),
            &first.join("nested/member"),
            &second.join("loader"),
            &second.join("nested/member"),
        ],
        &[&branch, &chain],
        &[],
    );
    let through_parent = chain.join("../loader");
    let branch_text = branch.to_str().unwrap();
    let chain_text = chain.to_str().unwrap();
    let absolute_target = second.join("nested");
    let mut views = Vec::new();
    for (target, bytes) in [
        (Path::new("a/nested"), b"A"),
        (absolute_target.as_path(), b"B"),
        (Path::new("a/nested"), b"A"),
    ] {
        if !views.is_empty() {
            fs::remove_file(&branch).unwrap();
        }
        symlink(target, &branch).unwrap();
        let view = prepare(&f, &policy, guest(7));
        assert_eq!(
            view.read_link(branch_text).unwrap(),
            target.to_str().unwrap()
        );
        assert_eq!(view.read_link(chain_text).unwrap(), "branch");
        assert_eq!(
            view.lookup(chain_text, GuestNamespaceOperation::Lstat)
                .unwrap()
                .kind(),
            GuestNamespaceNodeKind::Symlink
        );
        assert_eq!(
            view.lookup(chain_text, GuestNamespaceOperation::Stat)
                .unwrap()
                .kind(),
            GuestNamespaceNodeKind::Directory
        );
        known(
            &view,
            &format!("{chain_text}/"),
            GuestNamespaceOperation::ReadLink,
            GuestLookupError::NotSymlink,
        );
        assert_eq!(read(&view, through_parent.to_str().unwrap()), bytes);
        f.restored();
        views.push(view);
    }
    assert_eq!(read(&views[0], through_parent.to_str().unwrap()), b"A");
    assert_eq!(read(&views[1], through_parent.to_str().unwrap()), b"B");
    let bounded_input = format!("{chain_text}/{}", "x".repeat(4095 - chain_text.len()));
    assert!(matches!(
        views[2]
            .facts()
            .lookup(&bounded_input, GuestNamespaceOperation::Stat),
        Err(GuestLookupError::PathLimit)
    ));
    let root = host.path().to_str().unwrap();
    let at_hop_limit = format!("{root}/{}chain", "chain/../../".repeat(15));
    let over_hop_limit = format!("{root}/{}branch", "chain/../../".repeat(16));
    assert_eq!(
        views[2]
            .facts()
            .lookup(&at_hop_limit, GuestNamespaceOperation::Stat)
            .unwrap()
            .kind(),
        GuestNamespaceNodeKind::Directory
    );
    assert!(matches!(
        views[2]
            .facts()
            .lookup(&over_hop_limit, GuestNamespaceOperation::Stat),
        Err(GuestLookupError::AliasLimit)
    ));

    for invalid in ["chain", "loader", "/__slug_module"] {
        fs::remove_file(&branch).unwrap();
        symlink(invalid, &branch).unwrap();
        assert!(
            f.runtime
                .prepare_selected_guest_namespace_view(key(&f), Some(policy.dupe()), Some(guest(7)))
                .is_err(),
            "refuse cycle, undeclared or non-runtime target {invalid}"
        );
        f.restored();
    }
    assert_eq!(read(&views[2], through_parent.to_str().unwrap()), b"A");
    let staged_link = views[2].sources().test_image_path(4).join("leaf");
    fs::remove_file(&staged_link).unwrap();
    symlink("b/nested", staged_link).unwrap();
    let cloned_view = views[2].dupe();
    assert!(matches!(
        cloned_view.read_link(branch_text),
        Err(ViewError::Stale)
    ));
    assert!(!views[2].is_valid());
    assert!(matches!(
        views[1].list_directory(chain_text),
        Err(ViewError::Lookup(GuestLookupError::Unowned))
    ));
    drop((views, cloned_view));
    assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
}

#[test]
fn exact_host_runtime_absence_is_sparse_and_rechecked_before_export() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    let cache = host.path().join("cache");
    let preload = host.path().join("preload");
    let preload_text = preload.to_str().unwrap();
    fs::write(&cache, b"cache").unwrap();
    let policy = host_leaf_policy(&f.runtime, &[&cache], &[], &[&preload]);
    let first = prepare(&f, &policy, guest(7));
    let profile = first.facts().profile();
    let missing = profile.images().nth(1).unwrap();
    assert!(missing.is_missing_root());
    assert!(missing.entries().is_empty());
    assert_eq!(profile.totals().entries, 2);
    assert_eq!(profile.totals().file_bytes, 5);
    assert_eq!(
        profile.totals().descriptor_bytes,
        cache.as_os_str().len() + preload.as_os_str().len()
    );
    assert_eq!(missing.observations().observations().len(), 2);
    assert_eq!(first.sources().test_captured_count(), 1);
    assert_eq!(first.sources().test_stage_count(), 0);
    assert!(
        first
            .facts()
            .nodes()
            .iter()
            .all(|n| n.path() != preload_text)
    );
    for op in [
        GuestNamespaceOperation::Lstat,
        GuestNamespaceOperation::Access(4),
        GuestNamespaceOperation::ReadRegular,
        GuestNamespaceOperation::ReadLink,
    ] {
        known(&first, preload_text, op, GuestLookupError::Missing);
    }
    assert_eq!(read(&first, cache.to_str().unwrap()), b"cache");
    f.restored();

    let inserted = Cell::new(false);
    let changed = f.runtime.prepare_selected_guest_namespace_view_inner(
        key(&f),
        Some(policy.dupe()),
        Some(guest(7)),
        Some(&|phase| {
            if matches!(phase, selected_tool_source::ToolPhase::AfterCapture) {
                inserted.set(true);
                fs::write(&preload, b"appeared").unwrap();
            }
            Ok(())
        }),
    );
    assert!(inserted.get());
    assert!(changed.is_err());
    f.restored();
    known(
        &first,
        preload_text,
        GuestNamespaceOperation::Access(4),
        GuestLookupError::Missing,
    );
    fs::remove_file(&preload).unwrap();
    symlink("cache", &preload).unwrap();
    assert!(
        f.runtime
            .prepare_selected_guest_namespace_view(key(&f), Some(policy.dupe()), Some(guest(7)))
            .is_err()
    );
    f.restored();
    fs::remove_file(&preload).unwrap();
    let restored = prepare(&f, &policy, guest(7));
    known(
        &restored,
        preload_text,
        GuestNamespaceOperation::Access(4),
        GuestLookupError::Missing,
    );
    assert!(matches!(
        first.lookup(
            host.path().join("other").to_str().unwrap(),
            GuestNamespaceOperation::Stat
        ),
        Err(ViewError::Lookup(GuestLookupError::Unowned))
    ));
    assert!(matches!(
        restored.list_directory(host.path().to_str().unwrap()),
        Err(ViewError::Lookup(GuestLookupError::Unowned))
    ));
    f.restored();
    drop((first, restored));
    assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
}

#[test]
#[ignore = "actual Linux loader assets and preload; finite supervisor and explicit paths required"]
fn exact_host_runtime_loader_assets_and_missing_preload_are_certified() {
    let path = std::env::var_os("SLUG_RUNTIME_LOADER_SOURCE")
        .expect("select the actual nofollow interpreter file");
    let path = Path::new(&path);
    let alias = std::env::var_os("SLUG_RUNTIME_LOADER_ALIAS").expect("select the actual alias");
    let alias = Path::new(&alias);
    let interpreter = alias.join(path.file_name().unwrap());
    let cache = Path::new("/etc/ld.so.cache");
    let preload = Path::new("/etc/ld.so.preload");
    assert!(fs::symlink_metadata(path).unwrap().is_file());
    assert_eq!(
        fs::symlink_metadata(preload).unwrap_err().raw_os_error(),
        Some(libc::ENOENT)
    );
    let digest = sha2::Sha256::digest(fs::read(path).unwrap());
    let f = Fixture::new(&scratch_program(1));
    let libraries: Vec<std::path::PathBuf> =
        serde_json::from_str(&std::env::var("SLUG_RUNTIME_HOST_LIBRARIES").unwrap()).unwrap();
    assert!(!libraries.is_empty() && libraries.len() <= 32);
    let mut files = vec![path.to_owned(), cache.to_owned()];
    let mut aliases = vec![alias.to_owned()];
    for library in &libraries {
        if library == &interpreter {
            continue;
        }
        add_host_library(library, &mut files, &mut aliases);
    }
    let file_paths: Vec<_> = files.iter().map(|path| path.as_path()).collect();
    let alias_paths: Vec<_> = aliases.iter().map(|path| path.as_path()).collect();
    let policy = host_leaf_policy(&f.runtime, &file_paths, &alias_paths, &[preload]);
    let view = prepare(&f, &policy, guest(7));
    assert_eq!(
        view.read_link(alias.to_str().unwrap()).unwrap(),
        fs::read_link(alias).unwrap().to_str().unwrap()
    );
    let bytes = read(&view, interpreter.to_str().unwrap());
    assert_eq!(bytes.get(..4), Some(&b"\x7fELF"[..]));
    assert_eq!(sha2::Sha256::digest(&bytes), digest);
    for asset in libraries.iter().map(|path| path.as_path()).chain([cache]) {
        assert_eq!(
            sha2::Sha256::digest(read(&view, asset.to_str().unwrap())),
            sha2::Sha256::digest(fs::read(asset).unwrap())
        );
    }
    known(
        &view,
        preload.to_str().unwrap(),
        GuestNamespaceOperation::Access(4),
        GuestLookupError::Missing,
    );
    let image = view.facts().profile().images().next().unwrap();
    assert_eq!(image.entries().len(), 1);
    assert_eq!(image.source_root().as_path(), path);
    assert_eq!(
        view.lookup(interpreter.to_str().unwrap(), GuestNamespaceOperation::Stat)
            .unwrap()
            .path(),
        path.to_str().unwrap()
    );
    f.restored();
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
#[ignore = "actual native runtime volume; finite supervisor, SLUG_V2_BIN and real loader paths required"]
fn sealed_selected_workspace_preserves_loader_and_protects_generator() {
    use std::ffi::CString;
    use std::io::Read;
    use std::io::Write;
    use std::os::fd::AsFd;
    use std::os::fd::AsRawFd;
    use std::os::fd::FromRawFd;

    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::dice::source_service::SourceServiceScope;
    use crate::runtime::repository_physical_root::PhysicalRootError;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
    use crate::runtime::repository_physical_root::RepositoryRootResources;
    use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;
    use crate::runtime::repository_root_io::RootIo;
    use crate::runtime::repository_root_io::RootIoLimits;
    use crate::runtime::repository_root_io::WriteMode;

    let loader = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_SOURCE").unwrap());
    let alias = std::path::PathBuf::from(std::env::var_os("SLUG_RUNTIME_LOADER_ALIAS").unwrap());
    let interpreter = alias.join(loader.file_name().unwrap());
    let path = CString::new(interpreter.as_os_str().as_encoded_bytes()).unwrap();
    let mut generator_bytes = wire(1);
    // One ELF64 PT_INTERP segment with the actual guest alias spelling.
    generator_bytes[32..40].copy_from_slice(&64u64.to_le_bytes());
    generator_bytes[56] = 1;
    generator_bytes.resize(64 + 56, 0);
    generator_bytes[64] = 3;
    generator_bytes[72..80].copy_from_slice(&120u64.to_le_bytes());
    let path_len = (path.as_bytes_with_nul().len() as u64).to_le_bytes();
    generator_bytes[96..104].copy_from_slice(&path_len);
    generator_bytes[104..112].copy_from_slice(&path_len);
    generator_bytes.extend_from_slice(path.as_bytes_with_nul());
    let f = Fixture::new(&scratch_program_bytes(&generator_bytes));
    let positive = fs::read(&loader).unwrap();
    let literal = fs::read_link(&alias).unwrap();
    let host = tempfile::tempdir().unwrap();
    let absent = host.path().join("missing");
    let policy = host_leaf_policy(&f.runtime, &[&loader], &[&alias], &[&absent]);
    let view = prepare(&f, &policy, guest(7));

    let workspace = f.key.workspace().clone();
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(128 << 20, 256, 3 << 30).unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(24);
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
    let unmounted = resources.snapshot();
    let initialize = || {
        f.runtime
            .runtime
            .block_on(command.initialize_selected_scratch(
                view.facts().profile().tool_sources().prefix().dupe(),
                &|| true,
            ))
            .unwrap()
    };
    let scratch = initialize();
    let before = resources.snapshot();
    let foreign_scope = SourceServiceScope::new_command(
        scope.workspace().clone(),
        deadline,
        deadline + Duration::from_secs(3),
        SourceServiceLimits::default(),
        resources.clone(),
    )
    .unwrap();
    let foreign = RepositoryWorkspaceCommand::new(
        scope.workspace().clone(),
        2,
        slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(1, 1 << 20, 1 << 20).unwrap(),
        resources.clone(),
        foreign_scope,
        &|| true,
    )
    .unwrap();
    assert!(matches!(
        f.runtime.runtime.block_on(foreign.install_selected_runtime(
            &scratch,
            view.dupe(),
            &|| true
        )),
        Err(PhysicalRootError::Reservation),
    ));
    drop(foreign);
    let written_before = scope.snapshot().written_bytes;
    let mounted = f
        .runtime
        .runtime
        .block_on(command.install_selected_runtime(&scratch, view.dupe(), &|| true))
        .unwrap();
    assert_eq!(
        resources.snapshot().backing_bytes - before.backing_bytes,
        2 << 30
    );
    let limits = RootIoLimits {
        max_path_bytes: 4096,
        max_name_bytes: 255,
        max_depth: 32,
        max_entries: 32_768,
        max_directory_name_bytes: 1 << 20,
        max_file_bytes: 512 << 20,
        max_link_bytes: 4096,
    };
    for fd in [mounted.root_for_test(), mounted.mount_for_test()] {
        let root = RootIo::new(fd, limits).unwrap();
        let mut file = root
            .open_read_regular(loader.strip_prefix("/").unwrap())
            .unwrap();
        let mut body = Vec::new();
        file.read_to_end(&mut body).unwrap();
        assert_eq!(body, positive);
        assert_eq!(
            file.metadata().unwrap().permissions().mode() & 0o7777,
            0o755
        );
        let mut bytes = [0; 4097];
        assert_eq!(
            root.read_link(alias.strip_prefix("/").unwrap(), &mut bytes)
                .unwrap(),
            literal.as_os_str().as_encoded_bytes()
        );
        let generator = Path::new("__slug_module/bin/generator");
        assert_eq!(
            root.digest_file(generator, &|| true)
                .unwrap()
                .digest
                .as_slice(),
            sha2::Sha256::digest(&generator_bytes).as_slice()
        );
        for missing in [
            Path::new("__slug_module/config.json"),
            absent.strip_prefix("/").unwrap(),
        ] {
            assert_eq!(
                root.open_read_regular(missing).unwrap_err().raw_os_error(),
                Some(libc::ENOENT)
            );
        }
        assert_eq!(
            root.open_write_regular(generator, WriteMode::ReplaceRegular)
                .unwrap_err()
                .raw_os_error(),
            Some(libc::EROFS)
        );
    }
    let scratch_root = RootIo::new(scratch.root_for_test(), limits).unwrap();
    drop(
        scratch_root
            .open_write_regular(Path::new("still-writable"), WriteMode::CreateNew)
            .unwrap(),
    );
    assert_eq!(
        scope.snapshot().written_bytes - written_before,
        (positive.len() + generator_bytes.len()) as u64
    );
    // The same command and observed prefix can have a second live scratch
    // volume. Its different owning namespace must still refuse pairing.
    let substitute = initialize();
    assert!(matches!(
        f.runtime
            .runtime
            .block_on(command.attach_selected_workspace(substitute, mounted, &|| true,)),
        Err(PhysicalRootError::Reservation),
    ));
    assert_eq!(resources.snapshot().backing_bytes, before.backing_bytes);
    let mounted = f
        .runtime
        .runtime
        .block_on(command.install_selected_runtime(&scratch, view.dupe(), &|| true))
        .unwrap();
    let paired = f
        .runtime
        .runtime
        .block_on(command.attach_selected_workspace(scratch, mounted, &|| true))
        .unwrap();
    assert_eq!(
        resources.snapshot().backing_bytes - unmounted.backing_bytes,
        (2 << 30) + (128 << 20)
    );
    let open = |root: &File, path: &str, mode| -> std::io::Result<File> {
        let path = CString::new(path).unwrap();
        let fd = unsafe { libc::openat(root.as_raw_fd(), path.as_ptr(), mode | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    };
    let read = |root, path| {
        let mut body = Vec::new();
        open(root, path, libc::O_RDONLY)
            .unwrap()
            .read_to_end(&mut body)
            .unwrap();
        body
    };
    let loader_through_alias = alias
        .strip_prefix("/")
        .unwrap()
        .join(loader.file_name().unwrap());
    let generator = "__slug_module/bin/generator";
    // Only the detached recursive token carries the child mounts after the
    // setup namespace is reaped. The ordinary root FD pins sealed backing.
    let fd = paired.mount_for_test();
    assert_eq!(read(fd, loader_through_alias.to_str().unwrap()), positive);
    use crate::runtime::repository_physical_root::OpenError;
    use crate::runtime::repository_physical_root::OpenResult;
    for path in [&loader, &Path::new("/").join(&loader_through_alias)] {
        let spelling = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        let OpenResult::File(admitted) = paired.open_runtime_read(&spelling, &|| true).unwrap()
        else {
            panic!("certified runtime read");
        };
        let mut read_file = File::from(admitted.as_fd().try_clone_to_owned().unwrap());
        let mut bytes = Vec::new();
        read_file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, positive);
    }
    for (path, expected) in [
        (&absent, OpenError::NoEntry),
        (&loader.join("child"), OpenError::NotDirectory),
    ] {
        let spelling = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert!(matches!(
            paired.open_runtime_read(&spelling, &|| true),
            Ok(OpenResult::Error(actual)) if actual == expected
        ));
    }
    for path in [
        host.path().join("unproved"),
        Path::new("/__slug_module/config.json").to_path_buf(),
    ] {
        let spelling = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        assert!(paired.open_runtime_read(&spelling, &|| true).is_err());
    }
    open_probe::run(
        &paired,
        &resources,
        &Path::new("/").join(&loader_through_alias),
        &absent,
        &loader.join("child"),
        &positive,
    );

    assert_eq!(read(fd, generator), generator_bytes);
    assert_eq!(
        open(fd, generator, libc::O_WRONLY)
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EROFS)
    );
    let mut file = open(
        fd,
        "__slug_module/config.json",
        libc::O_WRONLY | libc::O_TRUNC,
    )
    .unwrap();
    file.write_all(b"writable").unwrap();
    drop(file);
    assert_eq!(read(fd, "__slug_module/config.json"), b"writable");
    assert_eq!(
        read(paired.scratch_for_test().root_for_test(), "config.json"),
        b"writable"
    );
    drop(paired);
    let released = resources.snapshot();
    assert_eq!(
        (
            released.retained_bytes,
            released.native_fds,
            released.backing_bytes
        ),
        (
            unmounted.retained_bytes,
            unmounted.native_fds,
            unmounted.backing_bytes
        )
    );

    // A sealed canonical loader without its demanded PT_INTERP spelling is
    // insufficient. The actual worker must refuse and reap the attachment.
    let incomplete = prepare(
        &f,
        &host_leaf_policy(&f.runtime, &[&loader], &[], &[&absent]),
        guest(7),
    );
    let scratch = initialize();
    let partial_runtime = f
        .runtime
        .runtime
        .block_on(command.install_selected_runtime(&scratch, incomplete, &|| true))
        .unwrap();
    assert!(matches!(
        f.runtime.runtime.block_on(command.attach_selected_workspace(scratch, partial_runtime, &|| true)),
        Err(PhysicalRootError::Io(error)) if error.to_string() == "selected interpreter lacks a sealed executable"
    ));
    let released = resources.snapshot();
    assert_eq!(
        (
            released.retained_bytes,
            released.native_fds,
            released.backing_bytes
        ),
        (
            unmounted.retained_bytes,
            unmounted.native_fds,
            unmounted.backing_bytes
        )
    );

    let scratch = initialize();
    let before = resources.snapshot();
    let staged = view.sources().test_image_path(0).join("leaf");
    fs::write(staged, vec![0; positive.len()]).unwrap();
    assert!(
        f.runtime
            .runtime
            .block_on(command.install_selected_runtime(&scratch, view.dupe(), &|| true))
            .is_err()
    );
    let after = resources.snapshot();
    assert_eq!(
        (after.retained_bytes, after.native_fds, after.backing_bytes),
        (
            before.retained_bytes,
            before.native_fds,
            before.backing_bytes
        )
    );
    f.restored();
}

fn source_occurrences(profile: &slug_loading_v2::ObservedRuntimeSourceProfile) -> (usize, usize) {
    // Count complete normal source occurrences, not the final deduplicated table.
    let ancestors = |root: &Path| root.ancestors().skip(1).count();
    let scratch = profile.tool_sources().prefix().prefix();
    let mut total = scratch.entries().len() + ancestors(Path::new(scratch.policy().guest_root()));
    let mut repeated_role = 0;
    for (role, source) in profile.tool_sources().sources().enumerate() {
        if let Some(metadata) = source.label_metadata() {
            let image = metadata.image();
            let rows = image.entries().len() + ancestors(image.source_root().as_path());
            total += rows;
            if role == 2 {
                repeated_role = rows;
            }
        }
    }
    for (request, image) in profile.requests().requests().zip(profile.images()) {
        total += image.entries().len() + ancestors(request.guest_prefix().as_path());
    }
    (total, repeated_role)
}

fn entry_policy(max_entries: usize) -> GuestNamespacePolicy {
    GuestNamespacePolicy::new(
        1001,
        1002,
        1001,
        1002,
        9,
        7,
        8,
        0o755,
        GuestNamespaceLimits {
            max_entries,
            ..GuestNamespaceLimits::default()
        },
    )
    .unwrap()
}

pub(in crate::runtime::dice) fn composite_fixture() -> (
    Fixture,
    tempfile::TempDir,
    tempfile::TempDir,
    RuntimeSourceDeclarationPolicy,
    SelectedGuestNamespaceFactsKey,
    Vec<u8>,
) {
    let download = tempfile::tempdir().unwrap();
    let generator = wire(4);
    fs::write(download.path().join("generator"), &generator).unwrap();
    let hash = format!("{:x}", sha2::Sha256::digest(&generator));
    let source = format!(
        r#"
def _tools(ctx):
    ctx.file('REPO.bazel','')
    ctx.file('BUILD.bazel',"exports_files(['marker'])\n")
    ctx.file('marker','producer')
    ctx.file('bin/tool',{},executable=True)
    ctx.file('lib/asset','writer-runtime')
tools_repo=repository_rule(implementation=_tools)
def _producer(ctx):
    tools_repo(name='tools')
producer=module_extension(implementation=_producer)
path_tag=tag_class(attrs={{'file':attr.label()}})
def _consumer(ctx):
    for module in ctx.modules:
        for tag in module.tags.path:
            marker=ctx.path(tag.file)
            parent=marker.dirname
            tool=parent.get_child('bin/tool')
            generator=ctx.path('generator')
            ctx.download(url='file://{}',output=generator,sha256='{}',executable=True)
            ctx.file('config','scratch-config')
            ctx.execute([generator,tool,tool], environment={{
                'TOOL_MARKER':str(marker),
                'TOOL_ROOT':str(parent),
            }})
    fail('no root tag')
ext=module_extension(implementation=_consumer,tag_classes={{'path':path_tag}})
"#,
        literal(&wire(5)),
        download.path().join("generator").display(),
        hash
    );
    let mut f = Fixture::new(&source);
    let module = fs::read_to_string(f.workspace.path().join("MODULE.bazel")).unwrap();
    fs::write(f.workspace.path().join("MODULE.bazel"),module.replace("use_repo(e, proof='proof')\n","use_repo(e, proof='proof')\nb=use_extension('//:ext.bzl','producer')\nuse_repo(b,tools='tools')\ne.path(file='@tools//:marker')\n")).unwrap();
    f.key = slug_loading_v2::HostSelectedExtensionScratchPrefixKey::new(
        f.runtime.repository_materializer.workspace().dupe(),
        discover_owner(&f.runtime),
        slug_bzlmod_v2::SelectedScratchPolicy::plain(),
    );
    let roles = SelectedToolSourcesPolicy::new(
        &[
            SelectedToolOperand {
                role: SelectedToolRole::Generator,
                argument_index: 0,
            },
            SelectedToolOperand {
                role: SelectedToolRole::Cargo,
                argument_index: 1,
            },
            SelectedToolOperand {
                role: SelectedToolRole::Rustc,
                argument_index: 2,
            },
        ],
        ElfMetadataPolicy::default(),
    )
    .unwrap();
    let k = SelectedGuestNamespaceFactsKey::new(RuntimeSourceProfileKey::new(
        SelectedExtensionToolSourceRequestsKey::new(f.key.clone(), roles),
    ));
    let host = tempfile::tempdir().unwrap();
    fs::write(host.path().join("asset"), "host").unwrap();
    fs::create_dir(f.workspace.path().join("runtime")).unwrap();
    fs::write(f.workspace.path().join("runtime/asset"), "workspace").unwrap();
    let budget = f.runtime.image_resources.descriptor_budget();
    let workspace = ImageChargedPath::pin_existing(
        f.runtime.repository_materializer.workspace().dupe(),
        budget,
    )
    .unwrap();
    let p = RuntimeSourceDeclarationPolicy::new(
        &workspace,
        &[
            RuntimeSourceDeclarationInput {
                source: RuntimeSourceSelectorInput::ExplicitHostDirectory {
                    anchor: host.path().to_str().unwrap(),
                },
                guest_mapping: slug_bzlmod_v2::RuntimeSourceGuestMappingInput::ExplicitPrefix(
                    "/external",
                ),
            },
            RuntimeSourceDeclarationInput {
                source: RuntimeSourceSelectorInput::WorkspaceRelativeDirectory {
                    relative: "runtime",
                },
                guest_mapping: slug_bzlmod_v2::RuntimeSourceGuestMappingInput::ExplicitPrefix(
                    "/workspace-runtime",
                ),
            },
            RuntimeSourceDeclarationInput {
                source: RuntimeSourceSelectorInput::SelectedToolOriginLabelParent {
                    role: SelectedToolRole::Cargo,
                    children: "lib",
                },
                guest_mapping: slug_bzlmod_v2::RuntimeSourceGuestMappingInput::ExplicitPrefix(
                    "/writer-runtime",
                ),
            },
        ],
        RuntimeSourceLimits::default(),
        budget,
    )
    .unwrap();
    (f, download, host, p, k, generator)
}

#[test]
fn guest_view_genuine_download_writer_workspace_host_original_reads_and_metadata() {
    let (f, download, host, p, k, generator) = composite_fixture();
    let budget = f.runtime.image_resources.descriptor_budget();
    let view = f
        .runtime
        .prepare_selected_guest_namespace_view(k.clone(), Some(p.dupe()), Some(guest(8)))
        .unwrap();
    assert_eq!(view.facts().profile().tool_sources().sources().len(), 3);
    assert_eq!(view.facts().profile().images().len(), 3);
    assert_eq!(read(&view, "/__slug_module/generator"), generator);
    assert_eq!(read(&view, "/__slug_module/config"), b"scratch-config");
    assert_eq!(read(&view, "/external/asset"), b"host");
    assert_eq!(read(&view, "/workspace-runtime/asset"), b"workspace");
    assert_eq!(read(&view, "/writer-runtime/asset"), b"writer-runtime");
    let tool = view
        .facts()
        .profile()
        .tool_sources()
        .sources()
        .nth(1)
        .unwrap()
        .selection()
        .spelling();
    assert_eq!(read(&view, tool), wire(5));
    let duplicate = view
        .facts()
        .profile()
        .tool_sources()
        .sources()
        .nth(2)
        .unwrap();
    assert_eq!(duplicate.selection().spelling(), tool);
    assert_eq!(read(&view, duplicate.selection().spelling()), wire(5));
    let tools = view.0.get().sources.tools();
    let first = tools
        .with_image_root(1, |root, _| nix::sys::stat::fstat(root).unwrap())
        .unwrap();
    let second = tools
        .with_image_root(2, |root, _| nix::sys::stat::fstat(root).unwrap())
        .unwrap();
    assert_eq!((first.st_dev, first.st_ino), (second.st_dev, second.st_ino));
    let parent = Path::new(tool).parent().unwrap().to_str().unwrap();
    assert_eq!(view.list_directory(parent).unwrap().len(), 1);
    assert_eq!(
        view.facts()
            .profile()
            .tool_sources()
            .sources()
            .nth(1)
            .unwrap()
            .label_metadata()
            .unwrap()
            .image(),
        duplicate.label_metadata().unwrap().image()
    );
    let (total, repeated_role) = source_occurrences(view.facts().profile());
    assert!(repeated_role > 0);
    let one_tree_cap = total - repeated_role;
    assert!(view.facts().nodes().len() <= one_tree_cap);
    let exact = f
        .runtime
        .prepare_selected_guest_namespace_view(k.clone(), Some(p.dupe()), Some(entry_policy(total)))
        .unwrap();
    assert_eq!(
        source_occurrences(exact.facts().profile()),
        (total, repeated_role)
    );
    assert_eq!(read(&exact, "/writer-runtime/asset"), b"writer-runtime");
    drop(exact);
    f.restored();
    let error = f
        .runtime
        .prepare_selected_guest_namespace_view(
            k.clone(),
            Some(p.dupe()),
            Some(entry_policy(one_tree_cap)),
        )
        .unwrap_err();
    let NativeDemandSessionError::Computation(error) = error else {
        panic!("occurrence cap must remain a normal namespace refusal")
    };
    assert!(matches!(
        error.downcast_ref::<slug_loading_v2::GuestNamespaceFactsError>(),
        Some(slug_loading_v2::GuestNamespaceFactsError::Limit)
    ));
    f.restored();

    assert_eq!(view.list_directory("/external").unwrap().len(), 1);
    assert_eq!(view.list_directory("/__slug_module").unwrap().len(), 2);
    for (index, node) in view.facts().nodes().iter().enumerate() {
        let m = node.metadata();
        assert_eq!(m.inode, index as u64 + 1);
        assert_eq!(m.device, 9);
        assert_eq!(m.uid, 1001);
        assert_eq!(m.gid, 1002);
        assert_eq!((m.epoch_seconds, m.epoch_nanoseconds), (7, 8));
        assert_eq!(m.block_size, 4096);
        assert_eq!(m.blocks, (m.size + 511) / 512);
        assert_eq!(m.mode & 0o777, node.mode());
        if matches!(node.kind(), GuestNamespaceNodeKind::Directory) {
            assert_eq!(m.size, 4096);
            assert_eq!(
                m.nlink,
                2 + view
                    .facts()
                    .children(index)
                    .iter()
                    .filter(|i| matches!(
                        view.facts().node(**i).unwrap().kind(),
                        GuestNamespaceNodeKind::Directory
                    ))
                    .count() as u64
            );
        } else {
            assert_eq!(m.nlink, 1);
        }
    }
    assert_eq!(
        view.lookup("/__slug_module", GuestNamespaceOperation::Lstat)
            .unwrap()
            .mode(),
        0o755
    );
    known(
        &view,
        "/__slug_module/generator",
        GuestNamespaceOperation::Access(2),
        GuestLookupError::ReadOnly,
    );
    view.lookup("/__slug_module/config", GuestNamespaceOperation::Access(2))
        .unwrap();
    known(
        &view,
        "/writer-runtime/missing",
        GuestNamespaceOperation::Lstat,
        GuestLookupError::Missing,
    );
    f.restored();
    let payload = f.runtime.scratch_resources.payload_budget().dupe();
    let budget = budget.dupe();
    let stage = view.0.get().sources.test_image_path(0).to_owned();
    let clone = view.dupe();
    drop(view);
    assert!(stage.exists());
    drop(p);
    drop(k);
    drop(f);
    drop(host);
    drop(download);
    assert_eq!(read(&clone, "/external/asset"), b"host");
    drop(clone);
    assert!(!stage.exists());
    retire(&payload, &budget);
}

#[test]
fn guest_view_certified_errno_sequential_path_and_shared_sticky_unknown() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    fs::write(host.path().join("asset"), "host").unwrap();
    fs::set_permissions(host.path().join("asset"), fs::Permissions::from_mode(0o666)).unwrap();
    fs::create_dir(host.path().join("denied")).unwrap();
    // The daemon must be able to enumerate the actual source. Guest denial
    // uses explicit nonowner credentials, rather than denying the capturer.
    fs::set_permissions(
        host.path().join("denied"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let p = host_policy(&f, host.path());
    let caller = GuestNamespacePolicy::new(
        1001,
        1002,
        1003,
        1004,
        9,
        7,
        8,
        0o755,
        GuestNamespaceLimits::default(),
    )
    .unwrap();
    let view = prepare(&f, &p, caller);
    for path in [
        "/external/asset/..",
        "/external/asset/.",
        "/external/asset/",
    ] {
        known(
            &view,
            path,
            GuestNamespaceOperation::Stat,
            GuestLookupError::NotDirectory,
        );
    }
    known(
        &view,
        "/external/nope",
        GuestNamespaceOperation::Stat,
        GuestLookupError::Missing,
    );
    known(
        &view,
        "/external/denied/nope",
        GuestNamespaceOperation::Stat,
        GuestLookupError::PermissionDenied,
    );
    known(
        &view,
        "/external/asset",
        GuestNamespaceOperation::ReadLink,
        GuestLookupError::NotSymlink,
    );
    known(
        &view,
        "/external",
        GuestNamespaceOperation::ReadRegular,
        GuestLookupError::IsDirectory,
    );
    known(
        &view,
        "/external/asset",
        GuestNamespaceOperation::Access(2),
        GuestLookupError::ReadOnly,
    );
    assert_eq!(read(&view, "//external/./asset"), b"host");
    assert_eq!(read(&view, "/external/../external/asset"), b"host");
    let clone = view.dupe();
    assert!(matches!(
        view.lookup("/unowned", GuestNamespaceOperation::Lstat),
        Err(ViewError::Lookup(GuestLookupError::Unowned))
    ));
    assert!(!clone.is_valid());
    assert!(matches!(
        clone.lookup("/external/asset", GuestNamespaceOperation::Lstat),
        Err(ViewError::Invalid)
    ));
    f.restored();
}

#[test]
fn guest_view_capture_tamper_bytes_mode_member_link_poison_without_semantic_rewrite() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    fs::write(host.path().join("asset"), "host").unwrap();
    let p = host_policy(&f, host.path());
    for kind in 0..4 {
        let view = prepare(&f, &p, guest(8));
        let stage = view.0.get().sources.test_image_path(0);
        let asset = stage.join("asset");
        match kind {
            0 => fs::write(&asset, "evil").unwrap(),
            1 => fs::set_permissions(&asset, fs::Permissions::from_mode(0o600)).unwrap(),
            2 => fs::write(stage.join("new"), "new").unwrap(),
            _ => {
                fs::remove_file(&asset).unwrap();
                symlink(host.path().join("asset"), &asset).unwrap();
            }
        }
        let expected = view
            .facts()
            .lookup("/external/asset", GuestNamespaceOperation::Lstat)
            .unwrap()
            .kind();
        assert!(matches!(expected, GuestNamespaceNodeKind::RegularFile(_)));
        let result = if kind == 2 {
            view.list_directory("/external").map(|_| ())
        } else {
            view.read_regular("/external/asset", &mut |_| Ok(()), &|| true)
        };
        assert!(result.is_err());
        assert!(!view.is_valid());
        assert!(matches!(
            view.lookup("/external/asset", GuestNamespaceOperation::Stat),
            Err(ViewError::Invalid)
        ));
        drop(view);
        assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
        f.restored();
    }
}

#[test]
fn guest_view_cancel_after_actual_chunk_is_provisional_and_releases_reader_credit() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    fs::write(host.path().join("asset"), vec![7; 128 * 1024]).unwrap();
    let p = host_policy(&f, host.path());
    let view = prepare(&f, &p, guest(8));
    let baseline = view.budget().used_bytes();
    let active = Cell::new(true);
    let chunks = Cell::new(0usize);
    let result = view.read_regular(
        "/external/asset",
        &mut |chunk| {
            assert_eq!(chunk.len(), 64 * 1024);
            chunks.set(chunks.get() + 1);
            active.set(false);
            Ok(())
        },
        &|| active.get(),
    );
    assert!(matches!(result, Err(ViewError::Cancelled)));
    assert_eq!(chunks.get(), 1);
    assert!(!view.is_valid());
    assert_eq!(view.budget().used_bytes(), baseline);
    f.restored();
}

#[test]
fn guest_view_source_mutation_refuses_export_and_recovery() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    let asset = host.path().join("asset");
    fs::write(&asset, "host").unwrap();
    let p = host_policy(&f, host.path());
    let changed = Cell::new(false);
    let result = f.runtime.prepare_selected_guest_namespace_view_inner(
        key(&f),
        Some(p.dupe()),
        Some(guest(8)),
        Some(&|phase| {
            if matches!(phase, selected_tool_source::ToolPhase::BeforeCapture)
                && !changed.replace(true)
            {
                fs::write(&asset, "changed").unwrap();
            }
            Ok(())
        }),
    );
    assert!(result.is_err());
    assert!(changed.get());
    assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
    f.restored();
    fs::write(&asset, "host").unwrap();
    let view = prepare(&f, &p, guest(8));
    assert_eq!(read(&view, "/external/asset"), b"host");
    assert!(view.is_valid());
    f.restored();
}

#[test]
fn guest_view_raw_some_restore_policy_a_b_a_none_pressure_and_repair() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    fs::write(host.path().join("asset"), "host").unwrap();
    let p = host_policy(&f, host.path());
    let budget = f.runtime.image_resources.descriptor_budget();
    let held = budget
        .try_reserve(budget.limit_bytes() - budget.used_bytes())
        .unwrap();
    assert!(
        f.runtime
            .prepare_selected_guest_namespace_view(key(&f), Some(p.dupe()), None)
            .unwrap_err()
            .to_string()
            .contains("missing guest policy")
    );
    let mut guard = NativeDemandAbortGuard::new(
        f.runtime
            .begin_native_demand_command()
            .unwrap()
            .into_command(),
    );
    guard.begin_attempt().unwrap();
    f.runtime.runtime.block_on(async {
        let data = guard.attempt_user_computation_data().unwrap();
        assert!(data.data.get::<GuestNamespaceTransaction>().is_err());
        let mut updater = f.runtime.dice.updater_with_data(data);
        guard.inject_attempt(&mut updater).unwrap();
        drop(f.runtime.request_revision.commit(updater).await);
    });
    f.runtime.runtime.block_on(f.runtime.dice.wait_for_idle());
    guard.seal_retry().unwrap();
    guard.discard().unwrap();
    drop(held);
    let a = prepare(&f, &p, guest(8));
    let b = prepare(&f, &p, guest(9));
    let again = prepare(&f, &p, guest(8));
    assert_ne!(a.facts().policy(), b.facts().policy());
    assert_eq!(a.facts().policy(), again.facts().policy());
    assert_eq!(read(&again, "/external/asset"), b"host");
    drop(a);
    drop(b);
    drop(again);
    f.restored();
    let runtime_key = key(&f);
    let (mut seed, _, reachable) =
        runtime_sources::tests::current_plan(&f, &p, runtime_key.profile_key());
    let mut inputs = seed.command().inputs.clone();
    inputs.request.guest_namespace = Some(guest(8));
    seed.command.as_mut().unwrap().inputs = inputs;
    seed.accept_selected_for_test(reachable).unwrap();
    drop(seed);
    let prior = f
        .runtime
        .native_demand_sessions
        .state
        .lock()
        .unwrap()
        .accepted
        .clone();
    let b = prepare(&f, &p, guest(9));
    assert_eq!(
        f.runtime
            .native_demand_sessions
            .state
            .lock()
            .unwrap()
            .accepted
            .inputs,
        prior.inputs
    );
    f.runtime.runtime.block_on(async {
        let updater = f
            .runtime
            .dice
            .updater_with_data(f.runtime.user_computation_data(None).unwrap());
        let mut tx = updater.existing_state().await;
        f.runtime.request_revision.bind_cycle_detector(&tx);
        let raw =
            RawGuestNamespacePolicyKey::new(f.runtime.repository_materializer.workspace().dupe());
        assert_eq!(tx.compute(&raw).await.unwrap(), Some(guest(8)));
        drop(tx);
    });
    f.runtime.runtime.block_on(f.runtime.dice.wait_for_idle());
    let held = budget
        .try_reserve(budget.limit_bytes() - budget.used_bytes())
        .unwrap();
    assert_eq!(
        b.facts()
            .lookup("/external/asset", GuestNamespaceOperation::Unsupported)
            .unwrap_err(),
        GuestLookupError::Unsupported
    );
    assert_eq!(
        b.facts()
            .lookup("/external/asset", GuestNamespaceOperation::Lstat)
            .unwrap_err(),
        GuestLookupError::ObservationRejected
    );
    assert!(b.is_valid());
    let chunks = Cell::new(0usize);
    assert!(matches!(
        b.read_regular(
            "/external/asset",
            &mut |_| {
                chunks.set(chunks.get() + 1);
                Ok(())
            },
            &|| true
        ),
        Err(ViewError::Lookup(GuestLookupError::ObservationRejected))
    ));
    assert_eq!(chunks.get(), 0);
    assert!(!b.is_valid());
    drop(held);
    drop(b);
    let repaired = prepare(&f, &p, guest(8));
    assert_eq!(read(&repaired, "/external/asset"), b"host");
    assert!(repaired.is_valid());
}

#[test]
fn guest_view_denied_final_root_and_nondirectory_tamper_are_sticky_stale() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    fs::write(host.path().join("asset"), "host").unwrap();
    let p = host_policy(&f, host.path());
    let other = GuestNamespacePolicy::new(
        1001,
        1002,
        1003,
        1004,
        9,
        7,
        8,
        0o755,
        GuestNamespaceLimits::default(),
    )
    .unwrap();
    // The runtime root's parent is a policy scaffold. There is no physical
    // parent Membership check which could detect these changes first.
    for (mode, operation, errno, changed_mode) in [
        (
            0o700,
            GuestNamespaceOperation::ListDirectory,
            GuestLookupError::PermissionDenied,
            0o755,
        ),
        (
            0o755,
            GuestNamespaceOperation::ReadRegular,
            GuestLookupError::IsDirectory,
            0o700,
        ),
        (
            0o755,
            GuestNamespaceOperation::ReadLink,
            GuestLookupError::NotSymlink,
            0o700,
        ),
        (
            0o777,
            GuestNamespaceOperation::Access(2),
            GuestLookupError::ReadOnly,
            0o755,
        ),
    ] {
        fs::set_permissions(host.path(), fs::Permissions::from_mode(mode)).unwrap();
        let view = prepare(&f, &p, other);
        known(&view, "/external", operation, errno);
        let clone = view.dupe();
        fs::set_permissions(
            view.0.get().sources.test_image_path(0),
            fs::Permissions::from_mode(changed_mode),
        )
        .unwrap();
        assert!(matches!(
            view.lookup("/external", operation),
            Err(ViewError::Stale)
        ));
        assert!(!clone.is_valid());
        assert!(matches!(
            clone.lookup("/external", GuestNamespaceOperation::Lstat),
            Err(ViewError::Invalid)
        ));
        drop(clone);
        drop(view);
        assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
        f.restored();
    }
    fs::set_permissions(host.path(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(host.path().join("asset"), fs::Permissions::from_mode(0o600)).unwrap();
    for (operation, path, errno, mutation) in [
        (
            GuestNamespaceOperation::Access(4),
            "/external/asset",
            GuestLookupError::PermissionDenied,
            0,
        ),
        (
            GuestNamespaceOperation::ReadLink,
            "/external/asset",
            GuestLookupError::NotSymlink,
            1,
        ),
        (
            GuestNamespaceOperation::Stat,
            "/external/asset/..",
            GuestLookupError::NotDirectory,
            2,
        ),
    ] {
        let view = prepare(&f, &p, other);
        known(&view, path, operation, errno);
        let asset = view.0.get().sources.test_image_path(0).join("asset");
        match mutation {
            0 => fs::set_permissions(&asset, fs::Permissions::from_mode(0o644)).unwrap(),
            1 => fs::write(&asset, "changed-length").unwrap(),
            _ => {
                fs::remove_file(&asset).unwrap();
                fs::create_dir(&asset).unwrap();
            }
        }
        assert!(matches!(
            view.lookup(path, operation),
            Err(ViewError::Stale)
        ));
        assert!(!view.is_valid());
        drop(view);
        f.restored();
    }
}

#[test]
fn guest_view_normal_alias_deny_is_typed_and_repairs() {
    let f = Fixture::new(&scratch_program(1));
    let host = tempfile::tempdir().unwrap();
    fs::write(host.path().join("asset"), "host").unwrap();
    symlink("asset", host.path().join("alias")).unwrap();
    let p = host_policy(&f, host.path());
    let error = f
        .runtime
        .prepare_selected_guest_namespace_view(key(&f), Some(p.dupe()), Some(guest(8)))
        .unwrap_err();
    let NativeDemandSessionError::Computation(error) = error else {
        panic!("normal alias error must remain typed")
    };
    assert!(matches!(
        error.downcast_ref::<slug_loading_v2::GuestNamespaceFactsError>(),
        Some(slug_loading_v2::GuestNamespaceFactsError::Runtime(
            slug_loading_v2::RuntimeSourcesError::Image(
                slug_workspace_v2::InputImageError::InvalidAlias
            )
        ))
    ));
    assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
    f.restored();
    fs::remove_file(host.path().join("alias")).unwrap();
    let repaired = prepare(&f, &p, guest(8));
    assert_eq!(read(&repaired, "/external/asset"), b"host");
    assert!(repaired.is_valid());
    f.restored();
}

#[test]
fn guest_view_genuine_current_label_tree_runtime_overlap_refuses_composition() {
    let (f, _download, _host, p, k, _) = composite_fixture();
    // Precreate storage before normal Label ancestor facts, just like the
    // production driver. No capture or completed profile is injected here.
    let storage = runtime_sources::prepare::Storage::new(&f.runtime, &p, None).unwrap();
    let (mut guard, initial, _) = runtime_sources::tests::current_plan(&f, &p, k.profile_key());
    let original_root = initial
        .tool_requests()
        .requests()
        .nth(1)
        .unwrap()
        .label_selection()
        .unwrap()
        .image_key()
        .source_root()
        .as_path();
    let collision = original_root.join("lib");
    let workspace = ImageChargedPath::pin_existing(
        f.runtime.repository_materializer.workspace().dupe(),
        f.runtime.image_resources.descriptor_budget(),
    )
    .unwrap();
    let overlap = RuntimeSourceDeclarationPolicy::new(
        &workspace,
        &[RuntimeSourceDeclarationInput {
            source: RuntimeSourceSelectorInput::SelectedToolOriginLabelParent {
                role: SelectedToolRole::Cargo,
                children: "lib",
            },
            guest_mapping: slug_bzlmod_v2::RuntimeSourceGuestMappingInput::ExplicitPrefix(
                collision.to_str().unwrap(),
            ),
        }],
        RuntimeSourceLimits::default(),
        f.runtime.image_resources.descriptor_budget(),
    )
    .unwrap();
    let mut inputs = guard.command().inputs.clone();
    inputs.request.runtime_sources = Some(overlap.dupe());
    inputs.request.guest_namespace = Some(guest(8));
    guard.command.as_mut().unwrap().inputs = inputs;
    let deadline = Instant::now() + Duration::from_secs(10);
    let (plan, reachable) = (0..128)
        .find_map(|_| {
            guard.begin_attempt().unwrap();
            let attempt = f
                .runtime
                .runtime
                .block_on(runtime_sources::attempt::plan(
                    &f.runtime,
                    &mut guard,
                    k.profile_key(),
                    deadline,
                    None,
                ))
                .unwrap();
            f.runtime.runtime.block_on(f.runtime.dice.wait_for_idle());
            match attempt {
                selected_tool_source::attempt::Attempt::Need(need) => {
                    selected_tool_source::progress_baseline(&mut guard, &need, deadline).unwrap();
                    None
                }
                selected_tool_source::attempt::Attempt::Complete(plan, selected) => {
                    let (_, reachable, terminal) = selected.sidecars.into_parts();
                    terminal.reset_to_idle().unwrap();
                    Some((plan, reachable))
                }
            }
        })
        .expect("same-command normal runtime plan must finish");
    assert_eq!(
        plan.requests().next().unwrap().guest_prefix().as_path(),
        collision
    );
    assert_eq!(
        plan.tool_requests()
            .requests()
            .nth(1)
            .unwrap()
            .label_selection()
            .unwrap()
            .image_key()
            .source_root()
            .as_path(),
        original_root
    );
    guard.command.as_mut().unwrap().scratch_metadata = Some(
        selected_tool_source::ScratchMetadataState::new(
            plan.tool_requests(),
            &f.runtime.scratch_resources,
        )
        .unwrap(),
    );
    let mut tools = selected_tool_source::declarations::Catalog::new(
        &f.runtime,
        plan.tool_requests(),
        deadline,
    )
    .unwrap();
    let runtime = runtime_sources::catalogue::Catalogue::new(
        &f.runtime,
        k.profile_key(),
        &plan,
        &reachable,
        deadline,
    )
    .unwrap();
    let error = (0..128)
        .find_map(|_| {
            guard.begin_attempt().unwrap();
            let attempt = f.runtime.runtime.block_on(attempt::sources(
                &f.runtime, &mut guard, &k, &plan, &mut tools, deadline, None,
            ));
            f.runtime.runtime.block_on(f.runtime.dice.wait_for_idle());
            match attempt {
                Err(error) => Some(error),
                Ok(selected_tool_source::attempt::Attempt::Need(need)) => {
                    runtime_sources::prepare::progress_sources(
                        &mut guard,
                        &need,
                        k.profile_key(),
                        &plan,
                        &reachable,
                        &tools,
                        &runtime,
                        deadline,
                    )
                    .unwrap();
                    None
                }
                Ok(selected_tool_source::attempt::Attempt::Complete(_, _)) => {
                    panic!("overlapping genuine source trees must not export facts")
                }
            }
        })
        .expect("normal namespace must finish with its typed collision");
    let NativeDemandSessionError::Computation(error) = error else {
        panic!("composition failure must remain typed")
    };
    assert!(matches!(
        error.downcast_ref::<slug_loading_v2::GuestNamespaceFactsError>(),
        Some(slug_loading_v2::GuestNamespaceFactsError::Collision)
    ));
    guard.discard().unwrap();
    drop(storage);
    assert_eq!(f.runtime.image_resources.logical_bytes_used(), 0);
    f.restored();
}

#[path = "tests/data.rs"]
mod data;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "open_probe.rs"]
mod open_probe;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "execute_probe.rs"]
pub(in crate::runtime::dice) mod execute_probe;
