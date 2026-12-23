//! Check the complete inherited environment before the first compiler launch.
use std::path::Component;
use std::path::Path;

use anyhow::Context;
use anyhow::ensure;
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;

// The offline Git mirror has a machine-local path. Pin that path in the
// reviewed envelope, independent of the environment supplied by the caller.
pub(super) fn authorize<'a>(
    body: &'a [u8],
    env: &RepositoryEnvironmentSnapshot,
) -> anyhow::Result<&'a [u8]> {
    let (hex, rows) = body
        .strip_prefix(b"git-config-path-sha256\t")
        .and_then(|rest| rest.split_at_checked(64))
        .context("missing compiler Git path pin")?;
    ensure!(
        !hex.iter().any(u8::is_ascii_uppercase),
        "noncanonical compiler Git path pin"
    );
    let pin = super::sha256(std::str::from_utf8(hex)?)?;
    ensure!(environment(env, &pin), "wrong compiler environment");
    rows.strip_prefix(b"\n")
        .context("missing compiler Git path terminator")
}

fn environment(env: &RepositoryEnvironmentSnapshot, git_path_sha256: &[u8; 32]) -> bool {
    let Some(git) = env.get("GIT_CONFIG_GLOBAL").map(AsRef::as_ref) else {
        return false;
    };
    // The permit pins the original path bytes. Never resolve or open the file.
    let path = Path::new(git);
    env.iter()
        .map(|entry| (entry.name(), entry.value().as_ref()))
        .eq([
            ("CC", "/usr/bin/gcc"),
            ("GIT_CONFIG_GLOBAL", git),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("HOME", "/__slug_module"),
            ("PATH", "/usr/bin:/bin"),
        ])
        && !git.contains('\0')
        && path.is_absolute()
        && path.file_name().is_some()
        && !path.components().any(|part| part == Component::ParentDir)
        && <[u8; 32]>::from(Sha256::digest(git.as_bytes())) == *git_path_sha256
}

const FIXTURE_GIT: &str = "/fixture/mirror.gitconfig";

fn fixture_entries() -> [Entry; 5] {
    [
        Entry::new("CC", "/usr/bin/gcc"),
        Entry::new("GIT_CONFIG_GLOBAL", FIXTURE_GIT),
        Entry::new("GIT_CONFIG_NOSYSTEM", "1"),
        Entry::new("HOME", "/__slug_module"),
        Entry::new("PATH", "/usr/bin:/bin"),
    ]
}

pub(super) fn fixture() -> (RepositoryEnvironmentSnapshot, String) {
    let pin = hex::encode(Sha256::digest(FIXTURE_GIT.as_bytes()));
    let header = format!("slug-locked-compiler-probe-v1\ngit-config-path-sha256\t{pin}\n");
    (
        RepositoryEnvironmentSnapshot::from_canonical(fixture_entries()).unwrap(),
        header,
    )
}

#[test]
fn locked_compiler_probe_requires_the_separate_git_path_pin() {
    let (env, header) = fixture();
    let line = header.split_once('\n').unwrap().1;
    let body = format!("{line}rows");
    assert_eq!(authorize(body.as_bytes(), &env).unwrap(), b"rows");
    for changed in [
        String::new(),
        line.replace('\n', "\r\n"),
        line.replace('\t', " "),
        line.replace('\t', "\t0"),
        line.replace('\n', ""),
        format!("git-config-path-sha256\t{}\n", "0".repeat(64)),
        format!(
            "git-config-path-sha256\t{}\n",
            hex::encode_upper(Sha256::digest(FIXTURE_GIT))
        ),
    ] {
        assert!(authorize(changed.as_bytes(), &env).is_err());
    }
}

#[test]
fn locked_compiler_probe_requires_only_the_five_pinned_environment_entries() {
    let pin = Sha256::digest(FIXTURE_GIT.as_bytes()).into();
    let entries = fixture_entries();
    let snapshot = |rows| RepositoryEnvironmentSnapshot::from_canonical(rows).unwrap();
    let valid = snapshot(entries.to_vec());
    assert!(environment(&valid, &pin));
    assert!(!environment(&valid, &[0; 32]));
    for (index, entry) in entries.iter().enumerate() {
        let mut rows = entries.to_vec();
        rows[index] = Entry::new(entry.name(), "/fixture/changed");
        assert!(!environment(&snapshot(rows.clone()), &pin));
        rows.remove(index);
        assert!(!environment(&snapshot(rows), &pin));
    }
    for name in ["LD_PRELOAD", "LD_LIBRARY_PATH"] {
        let mut rows = entries.to_vec();
        rows.insert(4, Entry::new(name, ""));
        assert!(!environment(&snapshot(rows), &pin));
    }
    for path in ["", "/", "relative", "/dir/../config", "/bad\0file"] {
        let mut rows = entries.to_vec();
        rows[1] = Entry::new("GIT_CONFIG_GLOBAL", path);
        let matching_pin = Sha256::digest(path.as_bytes()).into();
        assert!(!environment(&snapshot(rows), &matching_pin));
    }
}
