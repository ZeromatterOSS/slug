//! The single file batch after the six archives, rules_rust 0.73.0
//! rust/private/repositories.bzl:467–508. The caller controls dispatch.
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::RepositoryWorkspaceBody;
use slug_bzlmod_v2::RepositoryWorkspaceOperation as Operation;
use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;

use super::NativeDemandCommand;
use super::NativeDemandSessionError;
use super::refused;
use super::rust_archive;

pub(super) const COUNT: usize = 3;
pub(super) const BUILD_LEN: usize = 4_405;

// Bazel 9.2, Linux x86_64 nightly 2025-09-14, edition 2024, default link flags.
const BUILD_SHA256: [u8; 32] = [
    0xbc, 0x19, 0x2e, 0x74, 0x13, 0xea, 0x26, 0x00, 0x81, 0x0b, 0x3d, 0x8c, 0xfe, 0x8b, 0x26, 0xd3,
    0x05, 0xfa, 0x58, 0xfb, 0xaf, 0x6d, 0x7c, 0xd5, 0x27, 0xfe, 0x0c, 0xb9, 0xbb, 0xa3, 0x14, 0xfe,
];

pub(super) fn verify(
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceOperationDemand,
) -> Result<(), NativeDemandSessionError> {
    let request = demand.request();
    if request.index() != rust_archive::COUNT
        || !demand.selected_entries().is_empty()
        || !demand.declared_sources().is_empty()
        || build_digest(
            &command.inputs.request.repository_environment,
            request.reservation().repository().as_str(),
            request.operation(),
            demand.file_tail(),
        ) != Some(BUILD_SHA256)
    {
        return Err(refused("unexpected_rust_tools_files"));
    }
    Ok(())
}

fn file<'a>(op: &'a Operation, name: &str) -> Option<&'a RepositoryWorkspaceBody> {
    match op {
        Operation::File {
            path,
            body,
            mode: 0o755,
        } if path.as_str() == name => Some(body),
        _ => None,
    }
}

fn build_digest(
    env: &RepositoryEnvironmentSnapshot,
    repo: &str,
    head: &Operation,
    tail: &[Operation],
) -> Option<[u8; 32]> {
    let [build, marker] = tail else { return None };
    let build = file(build, "BUILD.bazel")?;
    // An empty override still selects the split(":") branch.
    if env.get("BAZEL_RUST_STDLIB_LINKFLAGS").is_some()
        || !file(head, "WORKSPACE.bazel")?
            .equals_slice(format!("workspace(name = \"{repo}\")").as_bytes())
        || build.len() != BUILD_LEN
        || !file(marker, repo)?.equals_slice(b"")
    {
        return None;
    }
    let mut hash = Sha256::new();
    build.for_each_chunk(&mut |chunk| hash.update(chunk));
    Some(hash.finalize().into())
}

#[test]
fn locked_rust_tools_archives_require_the_ordered_executable_files_and_default_flags() {
    use slug_bzlmod_v2::RepositoryEnvironmentEntry;

    let op = |path: &str, bytes: &[u8]| Operation::File {
        path: path.into(),
        body: bytes.to_vec().into(),
        mode: 0o755,
    };
    let repo = "rules_rust++rust+rust_linux_x86_64__x86_64-unknown-linux-gnu__nightly_tools";
    let ws = op(
        "WORKSPACE.bazel",
        br#"workspace(name = "rules_rust++rust+rust_linux_x86_64__x86_64-unknown-linux-gnu__nightly_tools")"#,
    );
    let bytes = [b'x'; 4_405];
    let build = op("BUILD.bazel", &bytes);
    let marker = op(repo, b"");
    let env = RepositoryEnvironmentSnapshot::empty();
    let tail = [build.clone(), marker.clone()];
    let actual = build_digest(&env, repo, &ws, &tail).unwrap();
    assert_eq!(actual, <[u8; 32]>::from(Sha256::digest(bytes)));
    assert_ne!(actual, BUILD_SHA256);
    for flags in ["", "-ldl:-lpthread"] {
        let changed =
            RepositoryEnvironmentSnapshot::from_canonical(vec![RepositoryEnvironmentEntry::new(
                "BAZEL_RUST_STDLIB_LINKFLAGS",
                flags,
            )])
            .unwrap();
        assert!(build_digest(&changed, repo, &ws, &tail).is_none());
    }
    assert!(build_digest(&env, repo, &ws, &tail[..1]).is_none());
    assert!(build_digest(&env, repo, &ws, &[marker.clone(), build.clone()]).is_none());
    assert!(
        build_digest(
            &env,
            repo,
            &ws,
            &[build.clone(), marker.clone(), op("REPO.bazel", b"")]
        )
        .is_none()
    );
    for (index, replacement) in [
        (0, op("WORKSPACE.bazel", b"workspace(name = \"other\")")),
        (1, op("BUILD", &bytes)),
        (1, op("BUILD.bazel", &bytes[1..])),
        (2, op("REPO.bazel", b"")),
        (2, op(repo, b"\n")),
        (2, Operation::Exists(repo.into())),
    ] {
        let mut files = [ws.clone(), build.clone(), marker.clone()];
        files[index] = replacement;
        assert!(build_digest(&env, repo, &files[0], &files[1..]).is_none());
    }
    for index in 0..3 {
        let mut files = [ws.clone(), build.clone(), marker.clone()];
        let Operation::File { mode, .. } = &mut files[index] else {
            unreachable!()
        };
        *mode = 0o644;
        assert!(build_digest(&env, repo, &files[0], &files[1..]).is_none());
    }
}
