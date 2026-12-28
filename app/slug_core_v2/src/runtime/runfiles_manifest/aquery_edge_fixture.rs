use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_bzlmod_v2::RepositoryEnvironmentEntry;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_configuration_v2::CommandConfigurationOccurrence;
use slug_configuration_v2::CommandConfigurationOverlay;
use slug_configuration_v2::NativeCommandOption;
use slug_identity_v2::TargetPattern;
use slug_query_v2::AqueryScope;

use crate::runtime::AcceptedCommand;
use crate::runtime::AqueryTextOptions;
use crate::runtime::ArchiveDistdirPolicy;
use crate::runtime::CqueryCommandError;
use crate::runtime::CqueryCommandEvaluation;
use crate::runtime::PreparedAqueryText;
use crate::runtime::WorkspaceRuntime;
use crate::runtime::dice::NativeDemandSessionError;
use crate::runtime::dice::source_preparation::locked_query::ConfiguredGoal;
use crate::runtime::dice::source_preparation::locked_query::GeneratedReceipt;
use crate::runtime::dice::source_preparation::locked_query::LockedQueryRequest;
use crate::runtime::dice::source_service::SourceServiceError;
use crate::runtime::path_observation::PathObservationKernelError;
use crate::runtime::repository_io::RepositorySessionError;

const MANIFEST_BYTES: u64 = 16 * 1024;
const HELPER_BYTES: u64 = 1024 * 1024;
const ADMISSION_BYTES: u64 = 64 * 1024;
const BAZEL_GRAPH_BYTES: u64 = 12 * 1024 * 1024;

fn read_bounded(path: &Path, field: &str, limit: u64) -> Vec<u8> {
    try_read_bounded(path, field, limit).unwrap_or_else(|error| panic!("{error}"))
}

fn try_read_bounded(path: &Path, field: &str, limit: u64) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err(format!("{field} must be an absolute path"));
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| format!("opening {field}: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("reading {field} metadata: {error}"))?;
    if !metadata.is_file() || !(1..=limit).contains(&metadata.len()) {
        return Err(format!(
            "{field} must be a nonempty regular file at most {limit} bytes"
        ));
    }
    let mut bytes = vec![0; metadata.len() as usize];
    file.read_exact(&mut bytes)
        .map_err(|error| format!("reading {field}: {error}"))?;
    let trailing = file
        .read(&mut [0])
        .map_err(|error| format!("checking {field} EOF: {error}"))?;
    if trailing != 0 {
        return Err(format!("{field} grew after the metadata check"));
    }
    Ok(bytes)
}

fn string<'a>(fixture: &'a Value, field: &str) -> &'a str {
    fixture[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} must be a string"))
}

pub(super) fn read_pinned(fixture: &Value, field: &str, digest_field: &str, limit: u64) -> Vec<u8> {
    let mut expected = [0; 32];
    hex::decode_to_slice(string(fixture, digest_field), &mut expected)
        .unwrap_or_else(|error| panic!("invalid {digest_field}: {error}"));
    let bytes = read_bounded(Path::new(string(fixture, field)), field, limit);
    let actual: [u8; 32] = Sha256::digest(&bytes).into();
    assert_eq!(actual, expected, "{field} SHA-256 differs from the fixture");
    bytes
}

pub(super) fn manifest() -> Value {
    let manifest = std::env::var_os("SLUG_AQUERY_EDGE_FIXTURE")
        .expect("set SLUG_AQUERY_EDGE_FIXTURE to the qualification manifest");
    let manifest = read_bounded(Path::new(&manifest), "fixture manifest", MANIFEST_BYTES);
    serde_json::from_slice(&manifest).expect("invalid qualification manifest JSON")
}

pub(super) fn is_installed_bootstrap(fixture: &Value) -> bool {
    fixture
        .get("production_edge_profile")
        .is_some_and(|profile| {
            assert_eq!(profile.as_str(), Some("installed_bootstrap"));
            true
        })
}

#[test]
#[ignore = "requires the protected self-workspace and pinned Bootstrap profile"]
fn installed_bootstrap_clean_compile_data_pair_preparation() {
    let fixture = manifest();
    assert!(is_installed_bootstrap(&fixture));
    let inputs = bootstrap_inputs(&fixture);
    super::dep_info::with_cquery(&inputs, |evaluation| {
        crate::runtime::configured_receipt::check_clean_compile_data_pair_preparation(evaluation);
    })
    .expect("protected pair preparation Cquery refused");
}

#[test]
#[ignore = "requires the reviewed installed Bootstrap workspace and retained inputs"]
fn installed_bootstrap_cquery_inherited_crate_comparison() {
    let fixture = manifest();
    assert!(is_installed_bootstrap(&fixture));
    check_bootstrap_cquery(&bootstrap_inputs(&fixture));
}

pub(super) fn check_bootstrap_cquery(inputs: &FixtureInputs) {
    let accepted = inputs.prepare_bootstrap_cquery();
    let evaluation = accepted
        .terminal()
        .as_ref()
        .as_ref()
        .expect("protected Cquery failed");
    crate::runtime::configured_receipt::check_installed_inherited_crate_turn(evaluation);
}

pub(super) fn bazel_rustc_dirname_stream(fixture: &Value) -> Result<Option<(&str, Vec<u8>)>, &'static str> {
    let Some(row) = fixture.get("rustc_dirname") else {
        return Ok(None);
    };
    if !is_installed_bootstrap(fixture) || row["scope"].as_str() != Some("bazel_only")
        || row["graph_sha256"].as_str().is_none()
        || row["graph_sha256"] != fixture["bazel_graph_sha256"]
    {
        return Err("rustc_dirname_bazel_scope");
    }
    let primary = row["primary"].as_str().ok_or("rustc_dirname_bazel_primary")?;
    let path = Path::new(row["path"].as_str().ok_or("rustc_dirname_bazel_sidecar")?);
    let graph = Path::new(fixture["bazel_graph"].as_str().ok_or("rustc_dirname_bazel_scope")?);
    if path.parent() != graph.parent() || path.file_name() != Some(std::ffi::OsStr::new("rustc-dirname-groups.bin")) {
        return Err("rustc_dirname_bazel_sidecar");
    }
    let bytes = try_read_bounded(path, "Bazel Rustc dirname groups", 12 + 4096 * 6)
        .map_err(|_| "rustc_dirname_bazel_sidecar")?;
    if row["sha256"].as_str() != Some(hex::encode(Sha256::digest(&bytes)).as_str()) {
        return Err("rustc_dirname_bazel_digest");
    }
    Ok(Some((primary, bytes)))
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn bazel_rustc_wrapper(fixture: &Value) -> Option<Result<Vec<u8>, &'static str>> {
    fixture.get("rustc_wrapper").map(|request| {
        const INVALID: &str = "rustc_wrapper_fixture_custody";
        if !is_installed_bootstrap(fixture) || request.as_object().is_none_or(|row|
            row.len() != 2 + usize::from(request.get("logical_words").is_some())
                + usize::from(request.get("contributors").is_some())) {
            return Err(INVALID);
        }
        let path = Path::new(request["path"].as_str().ok_or(INVALID)?);
        let graph = Path::new(fixture["bazel_graph"].as_str().ok_or(INVALID)?);
        if path.parent() != graph.parent()
            || path.file_name() != Some(std::ffi::OsStr::new("rustc-wrapper-args.json"))
        {
            return Err(INVALID);
        }
        let bytes = try_read_bounded(path, "Bazel Rustc wrapper roles", 8 << 10).map_err(|_| INVALID)?;
        if request["sha256"].as_str() != Some(hex::encode(Sha256::digest(&bytes)).as_str()) {
            return Err(INVALID);
        }
        Ok(bytes)
    })
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn bazel_rustc_logical_words(fixture: &Value) -> Option<Result<Vec<u8>, &'static str>> {
    fixture.get("rustc_wrapper")?.get("logical_words").map(|request| {
        const INVALID: &str = "rustc_logical_word_fixture_custody";
        if !is_installed_bootstrap(fixture) || request.as_object().is_none_or(|row| row.len() != 2) {
            return Err(INVALID);
        }
        let path = Path::new(request["path"].as_str().ok_or(INVALID)?);
        let graph = Path::new(fixture["bazel_graph"].as_str().ok_or(INVALID)?);
        if path.parent() != graph.parent() || path.file_name() != Some(std::ffi::OsStr::new("rustc-logical-words.json")) {
            return Err(INVALID);
        }
        let bytes = try_read_bounded(path, "Bazel Rustc logical words", crate::runtime::aquery_receipt::rustc_wrapper::MAX_LOGICAL_SIDECAR as u64).map_err(|_| INVALID)?;
        if request["sha256"].as_str() != Some(hex::encode(Sha256::digest(&bytes)).as_str()) {
            return Err(INVALID);
        }
        Ok(bytes)
    })
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn bazel_rustc_contributors(fixture: &Value) -> Option<Result<Vec<u8>, &'static str>> {
    fixture.get("rustc_wrapper")?.get("contributors").map(|request| {
        const INVALID: &str = "rustc_contributor_fixture_custody";
        if !is_installed_bootstrap(fixture) || request.as_object().is_none_or(|row| row.len() != 2) {
            return Err(INVALID);
        }
        let path = Path::new(request["path"].as_str().ok_or(INVALID)?);
        let graph = Path::new(fixture["bazel_graph"].as_str().ok_or(INVALID)?);
        if path.parent() != graph.parent()
            || path.file_name() != Some(std::ffi::OsStr::new("rustc-cache-contributors.json")) {
            return Err(INVALID);
        }
        let bytes = try_read_bounded(path, "Bazel Rustc cache contributors", 1 << 20).map_err(|_| INVALID)?;
        if request["sha256"].as_str() != Some(hex::encode(Sha256::digest(&bytes)).as_str()) {
            return Err(INVALID);
        }
        Ok(bytes)
    })
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn bazel_family_commands(fixture: &Value) -> Option<Result<Vec<u8>, &'static str>> {
    fixture.get("family_commands").map(|request| {
        const INVALID: &str = "family_command_fixture_custody";
        if !is_installed_bootstrap(fixture) || request.as_object().is_none_or(|row| row.len()!=2) {return Err(INVALID);}
        let path=Path::new(request["path"].as_str().ok_or(INVALID)?);
        let graph=Path::new(fixture["bazel_graph"].as_str().ok_or(INVALID)?);
        if path.parent()!=graph.parent() || path.file_name()!=Some(std::ffi::OsStr::new("bazel-family-commands.json")){return Err(INVALID);}
        let bytes=try_read_bounded(path,"Bazel family logical argv",4<<20).map_err(|_|INVALID)?;
        if request["sha256"].as_str()!=Some(hex::encode(Sha256::digest(&bytes)).as_str()){return Err(INVALID);}
        Ok(bytes)
    })
}

pub(super) fn rustc_family_commands(fixture: &Value) -> Option<Result<Vec<u8>, &'static str>> {
    fixture.get("rustc_family_commands").map(|request| {
        const INVALID: &str = "family_command_fixture_custody";
        if !is_installed_bootstrap(fixture) || request.as_object().is_none_or(|row| row.len()!=2) {return Err(INVALID);}
        let path=Path::new(request["path"].as_str().ok_or(INVALID)?);
        let graph=Path::new(fixture["bazel_graph"].as_str().ok_or(INVALID)?);
        if path.parent()!=graph.parent() || path.file_name()!=Some(std::ffi::OsStr::new("bazel-rustc-family-commands.json")){return Err(INVALID);}
        let bytes=try_read_bounded(path,"Bazel Rustc compact family logical words",4<<20).map_err(|_|INVALID)?;
        if request["sha256"].as_str()!=Some(hex::encode(Sha256::digest(&bytes)).as_str()){return Err(INVALID);}
        Ok(bytes)
    })
}

#[cfg(feature = "installed-cquery-diagnostic")]
const INVALID_WINDOW: &str = "rustc_family_window_fixture_custody";

/// Only the installed family comparison can opt into extra Rustc windows.
#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn rustc_family_windows(fixture: &Value) -> Result<&[Value], &'static str> {
    let Some(windows) = fixture.get("rustc_family_windows") else {
        return Ok(&[]);
    };
    const FIELDS: &[&str] = &[
        "production_edge_profile",
        "workspace",
        "registries",
        "distdirs",
        "repository_cache",
        "repository_environment",
        "helper",
        "helper_sha256",
        "admission",
        "admission_sha256",
        "configuration_flags",
        "bazel_graph",
        "bazel_graph_sha256",
        "family_commands",
        "rustc_family_commands",
        "rustc_family_windows",
    ];
    const FLAGS: &[&str] = &[
        "require_aquery_terminal_proof",
        "require_rustc_dirname_binding",
        "inspect_family_commands",
        "inspect_rustc_family_commands",
    ];
    let fields = fixture.as_object().ok_or(INVALID_WINDOW)?;
    if fields.len() != FIELDS.len() + FLAGS.len()
        || FIELDS.iter().any(|&key| !fields.contains_key(key))
        || FLAGS.iter().any(|&key| fixture[key] != true)
        || fixture["production_edge_profile"] != "installed_bootstrap"
    {
        return Err(INVALID_WINDOW);
    }
    let graph = Path::new(fixture["bazel_graph"].as_str().ok_or(INVALID_WINDOW)?);
    if !graph.is_absolute() || graph.file_name().is_none() {
        return Err(INVALID_WINDOW);
    }
    let valid_pin = |pin: &Value| {
        pin.as_str().is_some_and(|s| {
            s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    };
    for (field, name) in [
        ("family_commands", "bazel-family-commands.json"),
        ("rustc_family_commands", "bazel-rustc-family-commands.json"),
    ] {
        let request = &fixture[field];
        if request.as_object().is_none_or(|row| row.len() != 2)
            || Path::new(request["path"].as_str().ok_or(INVALID_WINDOW)?)
                != graph.with_file_name(name)
            || !valid_pin(&request["sha256"])
        {
            return Err(INVALID_WINDOW);
        }
    }
    let pins = windows.as_array().ok_or(INVALID_WINDOW)?;
    let default = &fixture["rustc_family_commands"]["sha256"];
    // Two owner ranges and one optional pass over the wide searches.
    // Each is read and released independently against the same graph.
    if !(1..=3).contains(&pins.len())
        || pins.iter().enumerate().any(|(i, pin)| {
            !valid_pin(pin) || pin == default || pins[..i].contains(pin)
        })
    {
        return Err(INVALID_WINDOW);
    }
    Ok(pins)
}

#[cfg(feature = "installed-cquery-diagnostic")]
pub(super) fn rustc_family_window(fixture: &Value, index: usize) -> Result<Vec<u8>, &'static str> {
    let pin = rustc_family_windows(fixture)?
        .get(index.checked_sub(1).ok_or(INVALID_WINDOW)?)
        .ok_or(INVALID_WINDOW)?;
    let graph = Path::new(fixture["bazel_graph"].as_str().ok_or(INVALID_WINDOW)?);
    let path = graph.with_file_name(format!("bazel-rustc-family-commands-{index}.json"));
    let bytes = try_read_bounded(&path, "Bazel Rustc family window", 4 << 20)
        .map_err(|_| INVALID_WINDOW)?;
    if pin.as_str() != Some(hex::encode(Sha256::digest(&bytes)).as_str()) {
        return Err(INVALID_WINDOW);
    }
    Ok(bytes)
}

#[cfg(feature = "installed-cquery-diagnostic")]
fn window_fixture(root: &Path) -> Value {
    serde_json::json!({
        "production_edge_profile": "installed_bootstrap", "workspace": root,
        "registries": [], "distdirs": [], "repository_cache": root, "repository_environment": {},
        "helper": root, "helper_sha256": "0".repeat(64), "admission": root, "admission_sha256": "1".repeat(64),
        "configuration_flags": [], "bazel_graph": root.join("graph.json"), "bazel_graph_sha256": "2".repeat(64),
        "require_aquery_terminal_proof": true, "require_rustc_dirname_binding": true,
        "inspect_family_commands": true, "inspect_rustc_family_commands": true,
        "family_commands": {"path": root.join("bazel-family-commands.json"), "sha256": "3".repeat(64)},
        "rustc_family_commands": {"path": root.join("bazel-rustc-family-commands.json"), "sha256": "4".repeat(64)},
        "rustc_family_windows": [hex::encode(Sha256::digest(b"first")), hex::encode(Sha256::digest(b"second"))],
    })
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn rustc_family_windows_require_family_only_profile_and_distinct_pins() {
    use serde_json::json;

    assert!(rustc_family_windows(&json!({})).unwrap().is_empty());
    let fixture = window_fixture(Path::new("/held"));
    assert_eq!(rustc_family_windows(&fixture).unwrap().len(), 2);
    for (key, value) in [
        ("production_edge_profile", json!("other")),
        ("require_aquery_terminal_proof", json!(false)),
        ("require_rustc_dirname_binding", json!(false)),
        ("inspect_family_commands", json!("true")),
        ("inspect_rustc_family_commands", json!(false)),
        ("compare_file_write_fields", json!(false)),
        ("bazel_graph", json!("graph.json")),
    ] {
        let mut bad = fixture.clone();
        bad[key] = value;
        assert!(rustc_family_windows(&bad).is_err(), "{key}");
    }
    let mut bad = fixture.clone();
    bad.as_object_mut().unwrap().remove("workspace");
    bad["rustc_wrapper"] = json!({});
    assert!(rustc_family_windows(&bad).is_err());
    for field in ["family_commands", "rustc_family_commands"] {
        let mut bad = fixture.clone();
        bad[field]["path"] = json!("/held/other.json");
        assert!(rustc_family_windows(&bad).is_err());
    }
    for pins in [
        json!(null),
        json!([]),
        json!([0]),
        json!(["a".repeat(63)]),
        json!(["A".repeat(64)]),
        json!(["z".repeat(64)]),
        json!(["4".repeat(64)]),
        json!(["a".repeat(64), "a".repeat(64)]),
        json!(["a".repeat(64), "b".repeat(64), "a".repeat(64)]),
        json!(["a".repeat(64), "b".repeat(64), "b".repeat(64)]),
        json!(["a".repeat(64), "b".repeat(64), "4".repeat(64)]),
        json!(["a".repeat(64), "b".repeat(64), "c".repeat(64), "d".repeat(64)]),
    ] {
        let mut bad = fixture.clone();
        bad["rustc_family_windows"] = pins;
        assert!(rustc_family_windows(&bad).is_err());
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn rustc_family_wide_window_requires_its_own_pinned_sibling() {
    let root = tempfile::tempdir().unwrap();
    let mut fixture = window_fixture(root.path());
    let third = root.path().join("bazel-rustc-family-commands-3.json");
    std::fs::write(&third, b"wide").unwrap();
    assert!(rustc_family_window(&fixture, 3).is_err());
    fixture["rustc_family_windows"]
        .as_array_mut()
        .unwrap()
        .push(Value::String(hex::encode(Sha256::digest(b"wide"))));
    assert_eq!(rustc_family_windows(&fixture).unwrap().len(), 3);
    assert_eq!(rustc_family_window(&fixture, 3).unwrap().as_slice(), b"wide");
    assert!(rustc_family_window(&fixture, 4).is_err());
    std::fs::write(&third, b"second").unwrap();
    assert!(rustc_family_window(&fixture, 3).is_err());
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[test]
fn rustc_family_window_reads_only_pinned_bounded_regular_siblings() {
    let root = tempfile::tempdir().unwrap();
    let mut fixture = window_fixture(root.path());
    let first = root.path().join("bazel-rustc-family-commands-1.json");
    let second = root.path().join("bazel-rustc-family-commands-2.json");
    std::fs::write(&first, b"first").unwrap();
    std::fs::write(&second, b"second").unwrap();
    assert_eq!(
        rustc_family_window(&fixture, 1).unwrap().as_slice(),
        b"first"
    );
    assert_eq!(
        rustc_family_window(&fixture, 2).unwrap().as_slice(),
        b"second"
    );
    for index in [0, 3, usize::MAX] {
        assert!(rustc_family_window(&fixture, index).is_err());
    }
    fixture["rustc_family_windows"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(rustc_family_window(&fixture, 2).is_err());
    std::fs::write(&first, b"second").unwrap();
    assert!(rustc_family_window(&fixture, 1).is_err());
    for size in [0, 4 << 20, (4 << 20) + 1] {
        let data = vec![0u8; size];
        fixture["rustc_family_windows"][0] = Value::String(hex::encode(Sha256::digest(&data)));
        std::fs::write(&first, data).unwrap();
        assert_eq!(rustc_family_window(&fixture, 1).is_ok(), size == 4 << 20);
    }
    std::fs::remove_file(&first).unwrap();
    std::os::unix::fs::symlink(&second, &first).unwrap();
    fixture["rustc_family_windows"][0] = Value::String(hex::encode(Sha256::digest(b"second")));
    assert!(rustc_family_window(&fixture, 1).is_err());
}

pub(super) fn bazel_graph(fixture: &Value) -> Vec<u8> {
    if is_installed_bootstrap(fixture) {
        return read_pinned(
            fixture,
            "bazel_graph",
            "bazel_graph_sha256",
            BAZEL_GRAPH_BYTES,
        );
    }
    read_bounded(
        Path::new(string(fixture, "bazel_graph")),
        "bazel_graph",
        BAZEL_GRAPH_BYTES,
    )
}

#[test]
#[should_panic(expected = "bazel_graph SHA-256 differs from the fixture")]
fn installed_bootstrap_bazel_graph_refuses_changed_bytes() {
    let graph = tempfile::NamedTempFile::new().unwrap();
    let original = b"graph A";
    std::fs::write(graph.path(), original).unwrap();
    let legacy = serde_json::json!({ "bazel_graph": graph.path() });
    assert_eq!(bazel_graph(&legacy).as_slice(), original);
    let mut fixture = legacy;
    fixture["production_edge_profile"] = serde_json::json!("installed_bootstrap");
    fixture["bazel_graph_sha256"] = serde_json::json!(hex::encode(Sha256::digest(original)));
    assert_eq!(bazel_graph(&fixture).as_slice(), original);
    std::fs::write(graph.path(), b"graph B").unwrap();
    drop(bazel_graph(&fixture));
}

#[test]
#[should_panic(expected = "bazel_graph_sha256 must be a string")]
fn installed_bootstrap_bazel_graph_requires_captured_sha256() {
    drop(bazel_graph(
        &serde_json::json!({ "production_edge_profile": "installed_bootstrap" }),
    ));
}

pub(super) fn bazel_file_write_text(fixture: &Value) -> Option<Result<Vec<u8>, String>> {
    fixture.get("bazel_file_write_text").map(|value| {
        let fields = value
            .as_object()
            .ok_or("invalid Bazel FileWrite witness manifest")?;
        if fixture["production_edge_profile"].as_str() != Some("installed_bootstrap")
            || fixture["compare_file_write_fields"].as_bool() != Some(true)
            || fields.len() != 5
            || value["scope"].as_str() != Some("installed_bootstrap_file_write_v1")
            || value["configuration_flags"].as_array().is_none()
            || value["configuration_flags"] != fixture["configuration_flags"]
            || value["bazel_graph_sha256"].as_str().is_none()
            || value["bazel_graph_sha256"] != fixture["bazel_graph_sha256"]
        {
            return Err("Bazel FileWrite witness differs from the protected graph scope".into());
        }
        let mut expected = [0; 32];
        let digest = value["sha256"]
            .as_str()
            .ok_or("missing Bazel FileWrite text digest")?;
        hex::decode_to_slice(digest, &mut expected)
            .map_err(|_| "invalid Bazel FileWrite text digest")?;
        let path = value["path"]
            .as_str()
            .ok_or("missing Bazel FileWrite text path")?;
        let bytes = try_read_bounded(
            Path::new(path),
            "Bazel FileWrite text",
            super::file_write_text::MAX_BYTES as u64,
        )?;
        let actual: [u8; 32] = Sha256::digest(&bytes).into();
        if actual != expected {
            return Err("Bazel FileWrite text SHA-256 differs from the fixture".into());
        }
        Ok(bytes)
    })
}

pub(super) fn bazel_native_environment_text(fixture: &Value) -> Option<Result<Vec<u8>, String>> {
    fixture.get("bazel_native_environment_text").map(|value| {
        let fields = value
            .as_object()
            .ok_or("invalid Bazel native environment witness manifest")?;
        if fixture["production_edge_profile"].as_str() != Some("installed_bootstrap")
            || fixture["compare_fixed_environment_map"].as_bool() != Some(true)
            || fields.len() != 5
            || value["scope"].as_str() != Some("installed_bootstrap_native_environment_text_v1")
            || value["configuration_flags"].as_array().is_none()
            || value["configuration_flags"] != fixture["configuration_flags"]
            || value["bazel_graph_sha256"].as_str().is_none()
            || value["bazel_graph_sha256"] != fixture["bazel_graph_sha256"]
        {
            return Err(
                "Bazel native environment witness differs from the protected graph scope".into(),
            );
        }
        let mut expected = [0; 32];
        let digest = value["sha256"]
            .as_str()
            .ok_or("missing Bazel native environment text digest")?;
        hex::decode_to_slice(digest, &mut expected)
            .map_err(|_| "invalid Bazel native environment text digest")?;
        let path = value["path"]
            .as_str()
            .ok_or("missing Bazel native environment text path")?;
        let bytes = try_read_bounded(
            Path::new(path),
            "Bazel native environment text",
            super::fixed_environment::NATIVE_TEXT_BYTES as u64,
        )?;
        let actual: [u8; 32] = Sha256::digest(&bytes).into();
        if actual != expected {
            return Err("Bazel native environment text SHA-256 differs from the fixture".into());
        }
        Ok(bytes)
    })
}

fn ordinary_query_inputs(fixture: &Value) -> FixtureInputs {
    let pair: [String; 2] = serde_json::from_value(fixture["registries"].clone()).unwrap();
    assert_ne!(pair[0], pair[1]);
    // Use the release configuration with the ordinary daemon's authority and clock.
    fixture_inputs_with_runtime(
        fixture,
        Vec::from(pair),
        true,
        |workspace, helper, expected| {
            let mut runtime = WorkspaceRuntime::new_for_installed_daemon(workspace, helper)?;
            runtime.compare_blocked_query(expected);
            Ok(runtime)
        },
    )
}

#[test]
#[ignore = "requires the pinned offline installed self-workspace fixture"]
fn installed_ordinary_blocked_query_matches_pins() {
    let fixture = manifest();
    assert_eq!(fixture["production_edge_profile"], "installed_no_admission");
    assert_ordinary_query_blocked(ordinary_query_inputs(&fixture));
}

#[test]
#[ignore = "requires the offline installed self-workspace and separate preparation policy"]
fn installed_ordinary_prepares_locked_query_and_discards() {
    let fixture = manifest();
    assert_eq!(fixture["production_edge_profile"], "installed_prepare_only");
    let authorization = read_pinned(
        &fixture,
        "prepare_admission",
        "prepare_admission_sha256",
        ADMISSION_BYTES,
    );
    let elapsed = check_ordinary_locked_query(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::Prepare(authorization.leak()),
    );
    println!(
        "SLUG_PREPARED_QUERY ordinal=0 discarded=true elapsed_ms={}",
        elapsed.as_millis()
    );
}

#[test]
#[ignore = "requires the offline installed self-workspace and explicit single Query launch policy"]
fn installed_ordinary_launches_locked_query_once_and_discards() {
    let fixture = manifest();
    assert_eq!(
        fixture["production_edge_profile"],
        "installed_locked_query_once"
    );
    let authorization = read_pinned(
        &fixture,
        "launch_admission",
        "launch_admission_sha256",
        ADMISSION_BYTES,
    );
    let elapsed = check_ordinary_locked_query(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::LaunchOnce(authorization.leak()),
    );
    println!(
        "SLUG_LAUNCHED_QUERY ordinal=0 code=0 stdout=0 stderr=0 discarded=true elapsed_ms={}",
        elapsed.as_millis()
    );
}

#[test]
#[ignore = "requires the offline installed self-workspace and explicit Query handoff policy"]
fn installed_ordinary_prepares_locked_generate_and_discards() {
    let fixture = manifest();
    assert_eq!(
        fixture["production_edge_profile"],
        "installed_locked_query_handoff"
    );
    let authorization = read_pinned(
        &fixture,
        "handoff_admission",
        "handoff_admission_sha256",
        ADMISSION_BYTES,
    );
    let elapsed = check_ordinary_locked_query(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::PrepareGenerate(authorization.leak()),
    );
    println!(
        "SLUG_PREPARED_GENERATE ordinal=1 discarded=true elapsed_ms={}",
        elapsed.as_millis()
    );
}

#[test]
#[ignore = "requires the offline installed self-workspace and explicit locked pair launch policy"]
fn installed_ordinary_launches_locked_pair_and_discards() {
    let fixture = manifest();
    assert_eq!(
        fixture["production_edge_profile"],
        "installed_locked_pair_launch"
    );
    let authorization = read_pinned(
        &fixture,
        "pair_admission",
        "pair_admission_sha256",
        ADMISSION_BYTES,
    );
    let (elapsed, entries) = check_ordinary_command(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::LaunchPair(authorization.leak()),
    );
    let generated = entries.expect("verified native Generate output");
    assert!(generated.owner.is_none());
    let entries = generated.entries;
    println!(
        "SLUG_LAUNCHED_PAIR ordinals=0,1 entries={entries} discarded=true elapsed_ms={}",
        elapsed.as_millis()
    );
}

#[test]
#[ignore = "requires the offline installed self-workspace and explicit locked owner policy"]
fn installed_ordinary_revalidates_locked_owner_and_discards() {
    let fixture = manifest();
    assert_eq!(fixture["production_edge_profile"], "installed_locked_owner");
    let authorization = read_pinned(
        &fixture,
        "owner_admission",
        "owner_admission_sha256",
        ADMISSION_BYTES,
    );
    let (elapsed, generated) = check_ordinary_command(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::ValidateOwner(authorization.leak()),
    );
    let generated = generated.expect("verified native Generate output");
    let owner = generated.owner.expect("verified terminal owner");
    assert!(owner.configured.is_none());
    println!(
        "SLUG_REVALIDATED_OWNER ordinals=0,1 entries={} repositories=455 watches={} events={} discarded=true elapsed_ms={}",
        generated.entries,
        owner.watches,
        owner.events,
        elapsed.as_millis()
    );
}

#[test]
#[ignore = "requires the offline self-workspace and explicit configured continuation policy"]
fn installed_ordinary_resumes_locked_configured_graph_and_discards() {
    let fixture = manifest();
    assert_eq!(
        fixture["production_edge_profile"],
        "installed_locked_configured"
    );
    let authorization = read_pinned(
        &fixture,
        "configured_admission",
        "configured_admission_sha256",
        ADMISSION_BYTES,
    );
    let (elapsed, generated) = check_ordinary_command(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::Configured(ConfiguredGoal::ObserveReservation, authorization.leak()),
    );
    let generated = generated.expect("verified native Generate output");
    let owner = generated.owner.expect("verified terminal owner");
    let graph = owner.configured.expect("verified configured graph request");
    assert!(graph.hub.is_none());
    assert!(graph.host.is_none());
    assert!(graph.toolchains.is_none());
    assert_eq!(graph.registry_reads, 0);
    println!(
        "SLUG_RESUMED_CONFIGURED ordinals=0,1 entries={} repositories=455 watches={} events={} path_retries={} hub_ordinal={} discarded=true elapsed_ms={}",
        generated.entries,
        owner.watches,
        owner.events,
        graph.path_retries,
        graph.ordinal,
        elapsed.as_millis()
    );
}

#[test]
#[ignore = "requires the offline self-workspace and explicit hub workspace policy"]
fn installed_ordinary_consumes_locked_hub_and_discards() {
    let fixture = manifest();
    assert_eq!(fixture["production_edge_profile"], "installed_locked_hub");
    let authorization = read_pinned(
        &fixture,
        "hub_admission",
        "hub_admission_sha256",
        ADMISSION_BYTES,
    );
    let (elapsed, generated) = check_ordinary_command(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::Configured(ConfiguredGoal::ConsumeHub, authorization.leak()),
    );
    let generated = generated.expect("verified native Generate output");
    let owner = generated.owner.expect("verified terminal owner");
    let graph = owner.configured.expect("verified configured request");
    let hub = graph.hub.expect("verified CLI direct load");
    assert_eq!(graph.registry_reads, 0);
    assert!(graph.host.is_none());
    assert!(graph.toolchains.is_none());
    println!(
        "SLUG_CONSUMED_HUB ordinals=0,1 entries={} repositories=455 watches={} events={} path_retries={} hub_ordinal={} files={} batches={} load=defs.bzl discarded=true elapsed_ms={}",
        generated.entries,
        owner.watches,
        owner.events,
        graph.path_retries,
        graph.ordinal,
        hub.files,
        hub.batches,
        elapsed.as_millis()
    );
}

#[test]
#[ignore = "requires the offline self-workspace and locked registry policy"]
fn installed_ordinary_consumes_locked_registry_and_discards() {
    let fixture = manifest();
    assert_eq!(
        fixture["production_edge_profile"],
        "installed_locked_registry"
    );
    let authorization = read_pinned(
        &fixture,
        "registry_admission",
        "registry_admission_sha256",
        ADMISSION_BYTES,
    );
    let (elapsed, generated) = check_ordinary_command(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::Configured(ConfiguredGoal::ConsumeRegistry, authorization.leak()),
    );
    let generated = generated.expect("verified native Generate output");
    let owner = generated.owner.expect("verified terminal owner");
    let graph = owner.configured.expect("verified configured request");
    let hub = graph.hub.expect("verified CLI direct load");
    assert_eq!(graph.registry_reads, 1);
    assert!(graph.host.is_none());
    assert!(graph.toolchains.is_none());
    println!(
        "SLUG_CONSUMED_REGISTRY ordinals=0,1 entries={} repositories=455 watches={} events={} path_retries={} hub_ordinal={} files={} batches={} load=defs.bzl registry_reads={} discarded=true elapsed_ms={}",
        generated.entries,
        owner.watches,
        owner.events,
        graph.path_retries,
        graph.ordinal,
        hub.files,
        hub.batches,
        graph.registry_reads,
        elapsed.as_millis()
    );
}

// Each ignored selector fixes its policy before the manifest is opened.
// The goal also requires an independent, scope-specific header in the pinned file.
macro_rules! platform_checks {
    ($($test:ident => $goal:ident, $suffix:literal;)+) => {
        $(
            #[test]
            #[ignore = "requires the offline self-workspace and the reviewed policy for this scope"]
            fn $test() {
                check_ordinary_platform(ConfiguredGoal::$goal, $suffix);
            }
        )+
    };
}

platform_checks! {
    installed_ordinary_consumes_locked_host_and_discards => ConsumeHost, "host";
    installed_ordinary_consumes_locked_toolchains_and_discards => ConsumeToolchains, "toolchains";
    installed_ordinary_consumes_locked_base_registry_and_discards => ConsumeBaseRegistry, "base_registry";
    installed_ordinary_consumes_locked_winsdk_and_discards => ConsumeWinSdk, "winsdk";
    installed_ordinary_consumes_locked_cc_toolchains_and_discards => ConsumeCcToolchains, "cc_toolchains";
    installed_ordinary_consumes_locked_shell_and_discards => ConsumeShell, "shell";
    installed_ordinary_consumes_locked_apple_and_discards => ConsumeApple, "apple";
    installed_ordinary_consumes_locked_proto_java_and_discards => ConsumeProtoJava, "proto_java";
    installed_ordinary_consumes_locked_java_proxy_and_discards => ConsumeJavaProxy, "java_proxy";
    installed_ordinary_consumes_locked_local_jdk_and_discards => ConsumeLocalJdk, "local_jdk";
    installed_ordinary_consumes_locked_remote_jdks_and_discards => ConsumeRemoteJdks, "remote_jdks";
    installed_ordinary_consumes_locked_python_and_discards => ConsumePython, "python";
    installed_ordinary_consumes_locked_python_hub_and_discards => ConsumePythonHub, "python_hub";
    installed_ordinary_consumes_locked_uv_and_discards => ConsumeUv, "uv";
    installed_ordinary_consumes_locked_kotlin_and_discards => ConsumeKotlin, "kotlin";
    installed_ordinary_consumes_locked_kotlin_capabilities_and_discards => ConsumeKotlinCapabilities, "kotlin_capabilities";
    installed_ordinary_consumes_locked_swift_and_discards => ConsumeSwift, "swift";
    installed_ordinary_consumes_locked_swift_local_and_discards => ConsumeSwiftLocal, "swift_local";
    installed_ordinary_consumes_locked_platform_metadata_and_discards => ConsumePlatformMetadata, "platform_metadata";
    installed_ordinary_consumes_locked_metadata_providers_and_discards => ConsumeMetadataProviders, "metadata_providers";
    installed_ordinary_consumes_locked_python_config_and_discards => ConsumePythonConfig, "python_config";
    installed_ordinary_consumes_locked_python_paths_and_discards => ConsumePythonPaths, "python_paths";
    installed_ordinary_consumes_locked_toolchain_pair_and_discards => ConsumeToolchainPair, "toolchain_pair";
    installed_ordinary_consumes_locked_rustc_archive_and_discards => ConsumeRustcArchive, "rustc_archive";
    installed_ordinary_consumes_locked_rust_tools_archives_and_discards => ConsumeRustToolsArchives, "rust_tools_archives";
    installed_ordinary_consumes_locked_rust_tools_files_and_discards => ConsumeRustToolsFiles, "rust_tools_files";
    installed_ordinary_consumes_locked_rust_tools_generation_and_discards => ConsumeRustToolsGeneration, "rust_tools_generation";
    installed_ordinary_consumes_locked_rust_tools_package_and_discards => ConsumeRustToolsPackage, "rust_tools_package";
    installed_ordinary_consumes_locked_rust_tools_glob_and_discards => ConsumeRustToolsGlob, "rust_tools_glob";
    installed_ordinary_consumes_locked_rust_tools_libraries_and_discards => ConsumeRustToolsLibraries, "rust_tools_libraries";
    installed_ordinary_consumes_locked_rust_tools_targets_and_discards => ConsumeRustToolsTargets, "rust_tools_targets";
    installed_ordinary_consumes_locked_compiler_inputs_and_discards => ConsumeCompilerInputs, "compiler_inputs";
    installed_ordinary_consumes_locked_compiler_probe_and_discards => ConsumeCompilerProbe, "compiler_probe";
    installed_ordinary_consumes_locked_compiler_tools_and_discards => ConsumeCompilerTools, "compiler_tools";
    installed_ordinary_consumes_locked_compiler_templates_and_discards => ConsumeCompilerTemplates, "compiler_templates";
}

fn check_ordinary_platform(goal: ConfiguredGoal, suffix: &str) {
    let fixture = manifest();
    assert_eq!(
        fixture["production_edge_profile"],
        format!("installed_locked_{suffix}")
    );
    let field = format!("{suffix}_admission");
    let authorization = read_pinned(
        &fixture,
        &field,
        &format!("{field}_sha256"),
        ADMISSION_BYTES,
    );
    let name = suffix.to_ascii_uppercase();
    let (elapsed, generated) = check_ordinary_command(
        ordinary_query_inputs(&fixture),
        LockedQueryRequest::Configured(goal, authorization.leak()),
    );
    let generated = generated.expect("verified native Generate output");
    let owner = generated.owner.expect("verified terminal owner");
    let graph = owner.configured.expect("verified configured request");
    let hub = graph.hub.expect("verified CLI direct load");
    let host = graph.host.expect("verified host constraints");
    if goal >= ConfiguredGoal::ConsumePythonConfig {
        assert_eq!(graph.registry_reads, 10);
    } else if goal >= ConfiguredGoal::ConsumePlatformMetadata {
        assert_eq!(graph.registry_reads, 9);
    } else if goal >= ConfiguredGoal::ConsumeSwift {
        assert_eq!(graph.registry_reads, 8);
    } else if goal >= ConfiguredGoal::ConsumeKotlin {
        assert_eq!(graph.registry_reads, 7);
    } else if goal >= ConfiguredGoal::ConsumePython {
        assert_eq!(graph.registry_reads, 6);
    } else if goal >= ConfiguredGoal::ConsumeProtoJava {
        assert_eq!(graph.registry_reads, 5);
    } else if goal >= ConfiguredGoal::ConsumeApple {
        assert_eq!(graph.registry_reads, 3);
    } else if goal >= ConfiguredGoal::ConsumeBaseRegistry {
        assert_eq!(graph.registry_reads, 2);
    } else {
        assert_eq!(graph.registry_reads, 1);
    }
    assert_eq!(host.files, 2);
    let mut detail = String::new();
    assert_eq!(
        graph.toolchains.is_some(),
        goal != ConfiguredGoal::ConsumeHost
    );
    if let Some(tools) = graph.toolchains {
        assert_eq!(tools.files, 2);
        assert!((1..=2).contains(&tools.batches));
        detail = format!(
            " toolchain_files=2 toolchain_batches={} toolchains=78",
            tools.batches
        );
    }
    assert_eq!(
        graph.winsdk.is_some(),
        goal >= ConfiguredGoal::ConsumeWinSdk
    );
    if let Some(sdk) = graph.winsdk {
        assert_eq!(sdk.files, 2);
        assert!((1..=2).contains(&sdk.batches));
        assert!(graph.winsdk_env_names <= 13);
        detail.push_str(&format!(
            " winsdk_files=2 winsdk_batches={} winsdk_env_names={} winsdk_toolchains=0",
            sdk.batches, graph.winsdk_env_names
        ));
    } else {
        assert_eq!(graph.winsdk_env_names, 0);
    }
    assert_eq!(
        graph.cc_toolchains.is_some(),
        goal >= ConfiguredGoal::ConsumeCcToolchains
    );
    if let Some(cc) = graph.cc_toolchains {
        assert_eq!((cc.files, cc.batches), (1, 1));
        assert!(graph.cc_env_names <= 1);
        detail.push_str(&format!(
            " cc_files=1 cc_batches=1 cc_env_names={} cc_snapshots=1 cc_toolchains=2",
            graph.cc_env_names
        ));
    } else {
        assert_eq!(graph.cc_env_names, 0);
    }
    assert_eq!(graph.shell.is_some(), goal >= ConfiguredGoal::ConsumeShell);
    if let Some(shell) = graph.shell {
        assert_eq!((shell.files, shell.batches), (1, 1));
        assert!(graph.shell_env_names <= 3);
        detail.push_str(&format!(
            " shell_files=1 shell_batches=1 shell_env_names={} shell_lookup=/usr/bin/bash shell_toolchains=5",
            graph.shell_env_names
        ));
    } else {
        assert_eq!(graph.shell_env_names, 0);
    }
    assert_eq!(graph.apple.is_some(), goal >= ConfiguredGoal::ConsumeApple);
    if let Some(apple) = graph.apple {
        assert_eq!((apple.files, apple.batches), (1, 1));
        assert!(graph.apple_env_names <= 2);
        detail.push_str(&format!(
            " apple_files=1 apple_batches=1 apple_env_names={} apple_snapshots=1 apple_toolchains=36",
            graph.apple_env_names
        ));
    } else {
        assert_eq!(graph.apple_env_names, 0);
    }
    assert_eq!(
        graph.java_proxy.is_some(),
        goal >= ConfiguredGoal::ConsumeJavaProxy
    );
    if let Some(proxy) = graph.java_proxy {
        assert_eq!(proxy.files, 2);
        assert!((1..=2).contains(&proxy.batches));
        detail.push_str(&format!(
            " java_proxy_files=2 java_proxy_batches={} java_load=proxy.bzl",
            proxy.batches
        ));
    }
    assert_eq!(
        graph.local_jdk.is_some(),
        goal >= ConfiguredGoal::ConsumeLocalJdk
    );
    if let Some(jdk) = graph.local_jdk {
        assert_eq!((jdk.files, jdk.batches, jdk.records), (2, 2, 3));
        assert_eq!(graph.jdk_env_names, 1);
        detail.push_str(
            " jdk_files=2 jdk_batches=2 jdk_records=3 jdk_env_names=1 javac_misses=2 java_exists=false jdk_toolchains=2",
        );
    } else {
        assert_eq!(graph.jdk_env_names, 0);
    }
    if goal >= ConfiguredGoal::ConsumeRemoteJdks {
        assert_eq!(graph.jdk_configs, 37);
        assert!((37..=74).contains(&graph.jdk_config_batches));
        detail.push_str(&format!(
            " jdk_configs=37 jdk_config_files=74 jdk_config_batches={} jdk_config_toolchains=74",
            graph.jdk_config_batches
        ));
    } else {
        assert_eq!((graph.jdk_configs, graph.jdk_config_batches), (0, 0));
    }
    if goal >= ConfiguredGoal::ConsumePython {
        assert_eq!(graph.python_env_names, 3);
        detail.push_str(" python_env_names=3");
    } else {
        assert_eq!(graph.python_env_names, 0);
    }
    assert_eq!(
        graph.python_hub.is_some(),
        goal >= ConfiguredGoal::ConsumePythonHub
    );
    if let Some(hub) = graph.python_hub {
        assert_eq!((hub.files, hub.records), (3, 3));
        assert!((1..=3).contains(&hub.batches));
        detail.push_str(&format!(
            " python_hub_files=3 python_hub_batches={} python_toolchains=30",
            hub.batches
        ));
    }
    assert_eq!(graph.uv.is_some(), goal >= ConfiguredGoal::ConsumeUv);
    if let Some(uv) = graph.uv {
        assert_eq!((uv.files, uv.records, uv.batches), (1, 1, 1));
        detail.push_str(" uv_files=1 uv_batches=1 uv_toolchains=1");
    }
    assert_eq!(
        graph.kotlin_capabilities.is_some(),
        goal >= ConfiguredGoal::ConsumeKotlinCapabilities
    );
    if let Some(kotlin) = graph.kotlin_capabilities {
        assert_eq!((kotlin.files, kotlin.records, kotlin.batches), (4, 4, 4));
        detail.push_str(" kotlin_files=4 kotlin_batches=4 kotlin_snapshots=1 kotlin_toolchains=1");
    }
    assert_eq!(
        graph.swift_local.is_some(),
        goal >= ConfiguredGoal::ConsumeSwiftLocal
    );
    if let Some(swift) = graph.swift_local {
        assert_eq!(graph.swift_env_names, 2);
        assert_eq!((swift.files, swift.records, swift.batches), (1, 1, 1));
        detail.push_str(
            " swift_env_names=2 swift_misses=4 swift_files=1 swift_batches=1 swift_toolchains=18",
        );
    } else {
        assert_eq!(graph.swift_env_names, 0);
    }
    if goal >= ConfiguredGoal::ConsumePlatformMetadata {
        detail.push_str(" metadata_files=2 pending_providers=3 python_config_ordinal=0");
    }
    if goal >= ConfiguredGoal::ConsumeMetadataProviders {
        detail.push_str(" mixed_paths=5 provider_reads=3");
    }
    if goal == ConfiguredGoal::ConsumeMetadataProviders {
        detail.push_str(" python_config_unused=true");
    }
    assert_eq!(
        graph.python_config.is_some(),
        goal >= ConfiguredGoal::ConsumePythonConfig
    );
    if let Some(config) = graph.python_config {
        assert_eq!((config.files, config.records), (5, 5));
        assert!((1..=5).contains(&config.batches));
        detail.push_str(&format!(
            " python_config_env_names=2 python_config_files=5 python_config_batches={} license_files=4 platform_modules=9",
            config.batches
        ));
    }
    assert_eq!(
        graph.python_paths != 0,
        goal >= ConfiguredGoal::ConsumePythonPaths
    );
    if graph.python_paths != 0 {
        detail.push_str(&format!(" python_paths={}", graph.python_paths));
    }
    if goal >= ConfiguredGoal::ConsumeToolchainPair {
        assert_eq!(graph.toolchain_slots, 2);
        detail.push_str(&format!(" toolchain_slots={}", graph.toolchain_slots));
    } else {
        assert_eq!(graph.toolchain_slots, 0);
    }
    let expected = match goal {
        ConfiguredGoal::ConsumeRustToolsFiles
        | ConfiguredGoal::ConsumeRustToolsGeneration
        | ConfiguredGoal::ConsumeRustToolsPackage
        | ConfiguredGoal::ConsumeRustToolsGlob
        | ConfiguredGoal::ConsumeRustToolsLibraries
        | ConfiguredGoal::ConsumeRustToolsTargets
        | ConfiguredGoal::ConsumeCompilerInputs
        | ConfiguredGoal::ConsumeCompilerProbe
        | ConfiguredGoal::ConsumeCompilerTools
        | ConfiguredGoal::ConsumeCompilerTemplates => (6, 3),
        ConfiguredGoal::ConsumeRustToolsArchives => (6, 0),
        ConfiguredGoal::ConsumeRustcArchive => (1, 0),
        _ => (0, 0),
    };
    assert_eq!((graph.rust_archives, graph.rust_files), expected);
    if graph.rust_archives > 0 {
        detail.push_str(" rustc_archive=true");
    }
    if graph.rust_archives > 1 {
        detail.push_str(&format!(" rust_archives={}", graph.rust_archives));
    }
    if graph.rust_files > 0 {
        detail.push_str(&format!(" rust_files={}", graph.rust_files));
    }
    assert_eq!(
        graph.rust_generation,
        matches!(
            goal,
            ConfiguredGoal::ConsumeRustToolsGeneration
                | ConfiguredGoal::ConsumeRustToolsPackage
                | ConfiguredGoal::ConsumeRustToolsGlob
                | ConfiguredGoal::ConsumeRustToolsLibraries
                | ConfiguredGoal::ConsumeRustToolsTargets
                | ConfiguredGoal::ConsumeCompilerInputs
                | ConfiguredGoal::ConsumeCompilerProbe
                | ConfiguredGoal::ConsumeCompilerTools
                | ConfiguredGoal::ConsumeCompilerTemplates
        )
    );
    if graph.rust_generation {
        detail.push_str(" rust_generation=true");
    }
    let paths = match goal {
        ConfiguredGoal::ConsumeRustToolsPackage => 5,
        ConfiguredGoal::ConsumeRustToolsGlob => 9,
        ConfiguredGoal::ConsumeRustToolsLibraries => 24,
        ConfiguredGoal::ConsumeRustToolsTargets
        | ConfiguredGoal::ConsumeCompilerInputs
        | ConfiguredGoal::ConsumeCompilerProbe
        | ConfiguredGoal::ConsumeCompilerTools
        | ConfiguredGoal::ConsumeCompilerTemplates => 37,
        _ => 0,
    };
    assert_eq!(graph.rust_package_paths, paths);
    if paths > 0 {
        detail.push_str(&format!(" rust_package_paths={paths}"));
    }
    let templates = goal == ConfiguredGoal::ConsumeCompilerTemplates;
    if templates || goal == ConfiguredGoal::ConsumeCompilerTools {
        let records = if templates { 8 } else { 5 };
        assert_eq!(graph.compiler_inputs, Some((29, records)));
        detail.push_str(&format!(
            " compiler_env_names=29 compiler_records={records} compiler_probes=2 compiler_paths={}",
            graph.compiler_paths
        ));
        if templates {
            detail.push_str(" compiler_template_paths=6 compiler_templates=3");
        }
    } else if goal == ConfiguredGoal::ConsumeCompilerProbe {
        assert_eq!(graph.compiler_inputs, Some((29, 4)));
        detail.push_str(" compiler_env_names=29 compiler_records=4 compiler_probes=1");
    } else if goal == ConfiguredGoal::ConsumeCompilerInputs {
        assert_eq!(graph.compiler_inputs, Some((29, 3)));
        detail.push_str(" compiler_env_names=29 compiler_records=3");
    } else {
        assert_eq!(graph.compiler_inputs, None);
    }
    assert_eq!(
        graph.compiler_paths != 0,
        templates || goal == ConfiguredGoal::ConsumeCompilerTools
    );
    assert_eq!(graph.compiler_template_paths, if templates { 6 } else { 0 });
    println!(
        "SLUG_CONSUMED_{name} ordinals=0,1 entries={} repositories=455 watches={} events={} path_retries={} hub_ordinal={} files={} batches={} load=defs.bzl registry_reads={} host_files={} host_batches={} constraints=x86_64,linux{detail} discarded=true elapsed_ms={}",
        generated.entries,
        owner.watches,
        owner.events,
        graph.path_retries,
        graph.ordinal,
        hub.files,
        hub.batches,
        graph.registry_reads,
        host.files,
        host.batches,
        elapsed.as_millis()
    );
}

fn check_ordinary_locked_query(
    inputs: FixtureInputs,
    authorization: LockedQueryRequest,
) -> std::time::Duration {
    let (elapsed, entries) = check_ordinary_command(inputs, authorization);
    assert!(entries.is_none(), "unexpected Generate result");
    elapsed
}

fn check_ordinary_command(
    inputs: FixtureInputs,
    authorization: LockedQueryRequest,
) -> (std::time::Duration, Option<GeneratedReceipt>) {
    let (request, root) = inputs
        .runtime
        .cquery_command_inputs(
            "//app/slug_cli_v2:slug",
            true,
            true,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Off,
            &inputs.registries,
            inputs.environment.clone(),
            inputs.configuration.clone(),
            inputs.archive_policy.clone(),
        )
        .unwrap();
    let receipt = inputs
        .runtime
        .qualify_locked_query(request, root, authorization)
        .unwrap_or_else(|error| panic!("locked Query qualification failed: {error}"));
    // A fresh request on this same runtime must still refuse without admission.
    assert_ordinary_query_blocked(inputs);
    receipt
}

fn assert_ordinary_query_blocked(inputs: FixtureInputs) {
    let mut refused = false;
    let result = inputs.runtime.cquery_command_with_preparation_diagnostic(
        "//app/slug_cli_v2:slug",
        true,
        true,
        BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
        BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
        LockfileMode::Off,
        &inputs.registries,
        inputs.environment,
        inputs.configuration,
        inputs.archive_policy,
        |error| {
            assert!(
                !cquery_preparation_capacity_refusal(error),
                "resource refusal"
            );
            assert!(
                matches!(
                    error,
                    NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                        ordinal: 0, stage: "admission", reason,
                    } if reason == "selected extension execution is disabled"
                ),
                "unexpected preparation failure"
            );
            refused = true;
        },
    );
    assert!(
        result.is_err() && refused,
        "missing ordinary admission refusal"
    );
    assert_eq!(inputs.runtime.blocked_query_result(), Some(Ok(())));
    println!("SLUG_BLOCKED_QUERY ordinal=0 site=matched generator=matched argv=12 issued=3,9,11");
}

pub(super) fn prepared_aquery(
    target: &str,
    check_bazel_graph: impl FnOnce(&[u8]),
) -> AcceptedCommand<PreparedAqueryText<'static>> {
    let fixture = manifest();
    check_bazel_graph(&bazel_graph(&fixture));
    prepared_aquery_from_manifest(&fixture, target)
}

pub(super) fn prepared_aquery_from_manifest(
    fixture: &Value,
    target: &str,
) -> AcceptedCommand<PreparedAqueryText<'static>> {
    let registry = string(fixture, "registry").to_owned();
    fixture_inputs(fixture, vec![registry], false).prepare_aquery(target, false)
}

pub(super) fn prepared_bootstrap_aquery(
    fixture: &Value,
) -> AcceptedCommand<PreparedAqueryText<'static>> {
    prepared_bootstrap_aquery_with_terminal_receipt(fixture, false)
}

pub(super) fn prepared_bootstrap_aquery_with_terminal_receipt(
    fixture: &Value,
    graph_receipt: bool,
) -> AcceptedCommand<PreparedAqueryText<'static>> {
    bootstrap_inputs(fixture).prepare_bootstrap_aquery(graph_receipt)
}

pub(super) fn bootstrap_inputs(fixture: &Value) -> FixtureInputs {
    let registries = fixture["registries"]
        .as_array()
        .expect("bootstrap registries must be the ordered Stage 0 registry pair");
    assert_eq!(registries.len(), 2, "expected overlay and base registry");
    let registries = registries
        .iter()
        .map(|registry| {
            registry
                .as_str()
                .expect("registry must be a string")
                .to_owned()
        })
        .collect::<Vec<_>>();
    assert_ne!(registries[0], registries[1], "registry roles must differ");
    fixture_inputs(fixture, registries, true)
}

pub(super) struct FixtureInputs {
    pub(super) runtime: WorkspaceRuntime,
    pub(super) registries: Vec<String>,
    pub(super) environment: RepositoryEnvironmentSnapshot,
    pub(super) configuration: CommandConfigurationOverlay,
    pub(super) archive_policy: ArchiveDistdirPolicy,
    #[cfg(feature = "native-probe-observer")]
    _source_attempt_report: Option<SourceAttemptReport>,
}

#[cfg(feature = "native-probe-observer")]
struct SourceAttemptReport(crate::runtime::probe_observer::ProbeGuard);

#[cfg(feature = "native-probe-observer")]
impl Drop for SourceAttemptReport {
    fn drop(&mut self) {
        let observer = self.0.observer();
        let report = serde_json::json!({
            "refusal": observer.source_attempt_refusal().map(|refusal| refusal.report()),
            "writer_retries": observer.writer_wait_report(),
        });
        println!("SLUG_INSTALLED_SOURCE_ATTEMPTS {report}");
    }
}

fn fixture_inputs(fixture: &Value, registries: Vec<String>, bootstrap: bool) -> FixtureInputs {
    fixture_inputs_with_runtime(
        fixture,
        registries,
        bootstrap,
        |workspace, helper, admission| {
            if bootstrap {
                WorkspaceRuntime::new_for_installed_bootstrap_daemon(workspace, helper, admission)
            } else {
                WorkspaceRuntime::new_with_installed_repository_launcher_and_cquery_admission(
                    workspace, helper, admission,
                )
            }
        },
    )
}

fn fixture_inputs_with_runtime(
    fixture: &Value,
    registries: Vec<String>,
    bootstrap: bool,
    construct: impl FnOnce(&Path, &'static [u8], &'static [u8]) -> anyhow::Result<WorkspaceRuntime>,
) -> FixtureInputs {
    let workspace = Path::new(string(fixture, "workspace"));
    assert!(
        workspace.is_absolute(),
        "workspace must be an absolute path"
    );
    assert!(
        registries
            .iter()
            .all(|registry| registry.starts_with("file:///")),
        "registries must be local"
    );
    let distdirs = fixture["distdirs"]
        .as_array()
        .expect("distdirs must be an array")
        .iter()
        .map(|value| value.as_str().expect("distdir must be a string").to_owned())
        .collect::<Vec<_>>();
    let archive_policy = ArchiveDistdirPolicy::from_request_with_cache(
        workspace,
        &distdirs,
        Some(string(fixture, "repository_cache")),
    )
    .expect("invalid fixture archive policy");
    let mut environment = fixture["repository_environment"]
        .as_object()
        .expect("repository_environment must be an object")
        .iter()
        .map(|(name, value)| {
            RepositoryEnvironmentEntry::new(
                name.as_str(),
                value
                    .as_str()
                    .expect("repository environment value must be a string"),
            )
        })
        .collect::<Vec<_>>();
    environment.sort_unstable_by(|a, b| a.name().cmp(b.name()));
    let environment = RepositoryEnvironmentSnapshot::from_canonical(environment)
        .expect("invalid canonical repository environment");
    let helper = read_pinned(fixture, "helper", "helper_sha256", HELPER_BYTES);
    let admission = read_pinned(fixture, "admission", "admission_sha256", ADMISSION_BYTES);
    // The isolated qualification process owns the pinned pair for the runtime lifetime.
    let helper = Box::leak(helper.into_boxed_slice());
    let admission = Box::leak(admission.into_boxed_slice());
    let runtime = construct(workspace, helper, admission)
        .expect("could not initialize the installed aquery runtime");
    let report_source_attempts = fixture["report_source_attempts"].as_bool().unwrap_or(false);
    assert!(
        !report_source_attempts || bootstrap && cfg!(feature = "native-probe-observer"),
        "source attempt reporting requires the installed bootstrap and native probe observer",
    );
    #[cfg(feature = "native-probe-observer")]
    let (runtime, source_attempt_report) = {
        let mut runtime = runtime;
        let report = report_source_attempts.then(|| {
            let guard = crate::runtime::probe_observer::ProbeGuard::install_for_test()
                .expect("could not install the bounded source attempt observer");
            runtime.attach_probe_observer(guard.observer());
            SourceAttemptReport(guard)
        });
        (runtime, report)
    };
    let configuration = if bootstrap {
        let flags = fixture["configuration_flags"]
            .as_array()
            .expect("bootstrap fixture requires the reviewed profile's configuration flags");
        assert!(
            (1..=32).contains(&flags.len()),
            "bootstrap configuration flag bound"
        );
        assert_eq!(
            flags
                .iter()
                .filter(|flag| flag.as_str() == Some("--compilation_mode=opt"))
                .count(),
            1,
            "bootstrap fixture requires exact opt compilation mode",
        );
        flags
            .iter()
            .map(|flag| {
                let (name, value) = flag
                    .as_str()
                    .and_then(|flag| flag.strip_prefix("--"))
                    .and_then(|flag| flag.split_once('='))
                    .expect("expected a joined bootstrap configuration flag");
                assert!(name.len() <= 256 && value.len() <= 4096);
                if name == "compilation_mode" {
                    assert_eq!(value, "opt");
                    CommandConfigurationOccurrence::native(
                        NativeCommandOption::CompilationMode,
                        Some(value),
                        false,
                    )
                } else {
                    CommandConfigurationOccurrence::validate_apparent_starlark_flag(
                        name,
                        Some(value),
                        false,
                    )
                    .expect("invalid bootstrap profile build setting");
                    CommandConfigurationOccurrence::starlark(name, Some(value), false)
                }
            })
            .collect::<Vec<_>>()
    } else {
        vec![CommandConfigurationOccurrence::starlark(
            "@rules_rust//rust/toolchain/channel",
            Some("nightly"),
            false,
        )]
    };
    FixtureInputs {
        runtime,
        registries,
        environment,
        configuration: configuration.into(),
        archive_policy,
        #[cfg(feature = "native-probe-observer")]
        _source_attempt_report: source_attempt_report,
    }
}

fn cquery_source_capacity_refusal(error: &SourceServiceError) -> bool {
    matches!(
        error,
        SourceServiceError::BootstrapActionPlanLimit { .. }
            | SourceServiceError::Limit(_)
            | SourceServiceError::BufferLimit
            | SourceServiceError::DecoderLimit
            | SourceServiceError::Allocation
            | SourceServiceError::RetainedBytes { .. }
    )
}

pub(super) fn cquery_preparation_capacity_refusal(mut error: &NativeDemandSessionError) -> bool {
    use NativeDemandSessionError as Demand;
    use RepositorySessionError as Repository;
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    use crate::runtime::repository_physical_root::PhysicalRootError as Physical;

    // Inspect a bounded number of typed wrappers. Never descend through a
    // cleanup error or decide custody from a formatted diagnostic.
    for _ in 0..8 {
        match error {
            Demand::SourceService(error)
            | Demand::Repository(
                Repository::SourceService(error)
                | Repository::NativeObservation(PathObservationKernelError::SourceService(error)),
            ) => return cquery_source_capacity_refusal(error),
            #[cfg(target_os = "linux")]
            Demand::Repository(Repository::NativeStorageLimit { .. }) => return true,
            #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
            Demand::RepositoryWorkspace(physical)
            | Demand::RepositoryWorkspaceAt { error: physical, .. } => {
                return match physical {
                    Physical::ResourceLimit { .. } | Physical::ResourceLimitAt { .. } => true,
                    Physical::SourceService(error) => cquery_source_capacity_refusal(error),
                    Physical::XzArchiveRetained(error) => cquery_source_capacity_refusal(&error.error),
                    _ => false,
                };
            }
            #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
            Demand::RetainedSourceReservationAt { error: inner, .. } => error = inner,
            Demand::Computation(inner) => {
                if let Some(demand) = inner.downcast_ref::<NativeDemandSessionError>() {
                    error = demand;
                } else {
                    return inner.downcast_ref::<SourceServiceError>()
                        .is_some_and(cquery_source_capacity_refusal);
                }
            }
            _ => return false,
        }
    }
    false
}

pub(super) type PreparedBootstrapCquery =
    AcceptedCommand<Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>>;

impl FixtureInputs {
    pub(super) fn prepare_bootstrap_cquery(&self) -> PreparedBootstrapCquery {
        self.prepare_bootstrap_cquery_observing(|_| {})
            .expect("protected Cquery preparation failed")
    }

    pub(super) fn try_prepare_bootstrap_cquery(
        &self,
    ) -> Result<PreparedBootstrapCquery, &'static str> {
        let mut capacity_refused = false;
        let found = self.prepare_bootstrap_cquery_observing(|error| {
            capacity_refused = cquery_preparation_capacity_refusal(error);
        });
        match found {
            Ok(accepted) => Ok(accepted),
            Err(CqueryCommandError::Request(_)) => Err("cquery_preparation_refused"),
            Err(_) if capacity_refused => Err("cquery_preparation_refused"),
            Err(error) => panic!("protected Cquery preparation failed: {error}"),
        }
    }

    fn prepare_bootstrap_cquery_observing(
        &self,
        preparation_error: impl FnOnce(&NativeDemandSessionError),
    ) -> Result<PreparedBootstrapCquery, CqueryCommandError> {
        const EXPRESSION: &str = "deps(//app/slug_cli_v2:slug)";
        self.runtime
            .require_cquery_bootstrap_graph_receipt(EXPRESSION, false, true)
            .unwrap();
        self.runtime
            .cquery_command_with_preparation_diagnostic(
                EXPRESSION,
                false,
                true,
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Off,
                &self.registries,
                self.environment.clone(),
                self.configuration.clone(),
                self.archive_policy.clone(),
                preparation_error,
            )
    }

    pub(super) fn prepare_bootstrap_aquery(
        &self,
        graph_receipt: bool,
    ) -> AcceptedCommand<PreparedAqueryText<'static>> {
        self.prepare_aquery("//app/slug_cli_v2:slug", graph_receipt)
    }

    fn prepare_aquery(
        &self,
        target: &str,
        graph_receipt: bool,
    ) -> AcceptedCommand<PreparedAqueryText<'static>> {
        let target = TargetPattern::parse(target).expect("invalid qualification aquery target");
        self.runtime
            .prepare_aquery_terminal(
                &target,
                AqueryScope::Deps,
                AqueryTextOptions {
                    include_file_write_contents: graph_receipt,
                    ..Default::default()
                },
                BzlmodCommandPolicyKey::from_flags(None, false)
                    .expect("invalid default command policy"),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                    .expect("invalid default environment policy"),
                LockfileMode::Off,
                &self.registries,
                self.environment.clone(),
                self.configuration.clone(),
                self.archive_policy.clone(),
                graph_receipt,
            )
            .expect("protected aquery preparation failed")
    }
}
