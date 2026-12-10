use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_bzlmod_v2::RepositoryEnvironmentEntry;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_configuration_v2::CommandConfigurationOccurrence;
use slug_identity_v2::TargetPattern;
use slug_query_v2::AqueryScope;

use crate::runtime::AcceptedCommand;
use crate::runtime::AqueryTextOptions;
use crate::runtime::ArchiveDistdirPolicy;
use crate::runtime::PreparedAqueryText;
use crate::runtime::WorkspaceRuntime;

const MANIFEST_BYTES: u64 = 16 * 1024;
const HELPER_BYTES: u64 = 1024 * 1024;
const ADMISSION_BYTES: u64 = 64 * 1024;
const BAZEL_GRAPH_BYTES: u64 = 12 * 1024 * 1024;

fn read_bounded(path: &Path, field: &str, limit: u64) -> Vec<u8> {
    assert!(path.is_absolute(), "{field} must be an absolute path");
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .unwrap_or_else(|error| panic!("opening {field}: {error}"));
    let metadata = file
        .metadata()
        .unwrap_or_else(|error| panic!("reading {field} metadata: {error}"));
    assert!(
        metadata.is_file() && (1..=limit).contains(&metadata.len()),
        "{field} must be a nonempty regular file at most {limit} bytes"
    );
    let mut bytes = vec![0; metadata.len() as usize];
    file.read_exact(&mut bytes)
        .unwrap_or_else(|error| panic!("reading {field}: {error}"));
    let trailing = file
        .read(&mut [0])
        .unwrap_or_else(|error| panic!("checking {field} EOF: {error}"));
    assert_eq!(trailing, 0, "{field} grew after the metadata check");
    bytes
}

fn string<'a>(fixture: &'a Value, field: &str) -> &'a str {
    fixture[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} must be a string"))
}

fn read_pinned(fixture: &Value, field: &str, digest_field: &str, limit: u64) -> Vec<u8> {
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

pub(super) fn bazel_graph(fixture: &Value) -> Vec<u8> {
    read_bounded(
        Path::new(string(fixture, "bazel_graph")),
        "bazel_graph",
        BAZEL_GRAPH_BYTES,
    )
}

pub(super) fn prepared_aquery(
    target: &str,
    check_bazel_graph: impl FnOnce(&[u8]),
) -> AcceptedCommand<PreparedAqueryText<'static>> {
    let target = TargetPattern::parse(target).expect("invalid qualification aquery target");
    let fixture = manifest();
    let workspace = Path::new(string(&fixture, "workspace"));
    assert!(
        workspace.is_absolute(),
        "workspace must be an absolute path"
    );
    let registry = string(&fixture, "registry");
    assert!(registry.starts_with("file:///"), "registry must be local");
    let distdirs = fixture["distdirs"]
        .as_array()
        .expect("distdirs must be an array")
        .iter()
        .map(|value| value.as_str().expect("distdir must be a string").to_owned())
        .collect::<Vec<_>>();
    let archive_policy = ArchiveDistdirPolicy::from_request_with_cache(
        workspace,
        &distdirs,
        Some(string(&fixture, "repository_cache")),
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
    let helper = read_pinned(&fixture, "helper", "helper_sha256", HELPER_BYTES);
    let admission = read_pinned(&fixture, "admission", "admission_sha256", ADMISSION_BYTES);
    check_bazel_graph(&bazel_graph(&fixture));
    // The installed constructor normally receives embedded bytes. The isolated
    // qualification process owns this pair for the same lifetime.
    let runtime = WorkspaceRuntime::new_with_installed_repository_launcher_and_cquery_admission(
        workspace,
        Box::leak(helper.into_boxed_slice()),
        Box::leak(admission.into_boxed_slice()),
    )
    .expect("could not initialize the installed aquery runtime");
    let configuration = vec![CommandConfigurationOccurrence::starlark(
        "@rules_rust//rust/toolchain/channel",
        Some("nightly"),
        false,
    )];
    runtime
        .prepare_aquery_text_with_repository_environment_and_distdirs(
            &target,
            AqueryScope::Deps,
            AqueryTextOptions::default(),
            BzlmodCommandPolicyKey::from_flags(None, false)
                .expect("invalid default command policy"),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .expect("invalid default environment policy"),
            LockfileMode::Off,
            &[registry.to_owned()],
            environment,
            configuration.into(),
            archive_policy,
        )
        .expect("protected aquery preparation failed")
}
