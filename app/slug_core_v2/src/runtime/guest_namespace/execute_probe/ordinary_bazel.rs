use std::path::Path;
use std::process::Command;

use super::Fixture;

pub(super) fn check(fixture: &Fixture, distdir: &Path, configured: bool) {
    let Some(bazel) = std::env::var_os("SLUG_V2_BAZEL") else {
        return;
    };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let output = tempfile::tempdir().unwrap();
    let result = Command::new("/usr/bin/python3")
        .current_dir(repo)
        .args(["-B", "-m", "tools.v2_oracle.ordinary_extension_compare"])
        .arg(bazel)
        .arg(fixture.workspace.path())
        .arg(distdir)
        .arg(output.path())
        .arg(if configured { "cquery" } else { "query" })
        .status()
        .unwrap();
    assert!(result.success(), "Bazel comparison failed: {result}");
}
