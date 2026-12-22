//! An ordinary daemon has no fixed acquisition scope. Its writer owns the offline limit.

use std::fs;
use std::time::Duration;
use std::time::Instant;

use base64::Engine;
use slug_bzlmod_v2::OverrideAttributeKey;
use slug_bzlmod_v2::RepoRuleId;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;

use super::*;
use crate::runtime::ArchiveDistdirPolicy;
use crate::runtime::dice::source_service::SourceServiceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
use crate::runtime::repository_physical_root::RepositoryRootResources;

const PAYLOAD: &[u8] = b"verified command-local archive\n";
const MODULE: &[u8] = b"module(name = 'probe')\n";
// Same separator and -p1 paths as rules_shell's version patch. Patch a
// different file so final registry MODULE placement cannot hide a skipped edit.
const PATCH: &str = "===================================================================
--- a/payload
+++ b/payload
@@ -1,1 +1,1 @@
-verified command-local archive
+patched
";

fn sri(bytes: &[u8]) -> OverrideAttributeValue {
    OverrideAttributeValue::String(
        format!(
            "sha256-{}",
            base64::engine::general_purpose::STANDARD.encode(Sha256::digest(bytes))
        )
        .into(),
    )
}

fn request(workspace: &NormalizedAbsolutePath) -> Arc<RepositoryMaterializationRequest> {
    let root = workspace.as_path();
    fs::write(root.join("MODULE.bazel"), MODULE).unwrap();
    fs::create_dir(root.join("dist")).unwrap();
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::default(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(PAYLOAD.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "payload", PAYLOAD).unwrap();
    let archive = tar.into_inner().unwrap().finish().unwrap();
    fs::write(root.join("dist/probe.tar.gz"), &archive).unwrap();
    let string = |s: &str| OverrideAttributeValue::String(s.into());
    let urls = |s: &str| OverrideAttributeValue::Iterable(Arc::new([string(s)]));
    let empty = || OverrideAttributeValue::Map(Arc::new(SmallMap::new()));
    let module = url::Url::from_file_path(root.join("MODULE.bazel")).unwrap();
    tests::native_request(
        workspace,
        "probe+",
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:http.bzl")
                    .unwrap(),
                rule_name: "http_archive".into(),
            },
            attributes: Arc::new(SmallMap::from_iter([
                (
                    compact_str::CompactString::new("urls"),
                    urls("https://127.0.0.1:1/probe.tar.gz"),
                ),
                ("integrity".into(), sri(&archive)),
                ("strip_prefix".into(), string("")),
                ("remote_patches".into(), empty()),
                ("remote_file_urls".into(), empty()),
                ("remote_file_integrity".into(), empty()),
                ("remote_patch_strip".into(), OverrideAttributeValue::Int(0)),
                ("remote_module_file_urls".into(), urls(module.as_str())),
                ("remote_module_file_integrity".into(), sri(MODULE)),
            ])),
        },
        RepositoryMaterializationKind::Immutable,
    )
}

fn command(
    workspace: &NormalizedAbsolutePath,
    bank: Arc<RepositoryRootResources>,
    allow_network: bool,
) -> Arc<SourceServiceScope> {
    let work = Instant::now() + Duration::from_secs(27);
    SourceServiceScope::new_command(
        workspace.clone(),
        work,
        work + Duration::from_secs(3),
        SourceServiceLimits {
            allow_network,
            ..Default::default()
        },
        bank,
    )
    .unwrap()
}

struct Fixture {
    root: tempfile::TempDir,
    actor: RepositoryMaterializer,
    token: RepositorySessionToken,
    owner: Arc<SourceServiceScope>,
    request: Arc<RepositoryMaterializationRequest>,
}

impl Fixture {
    fn new(allow_network: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(root.path().canonicalize().unwrap()).unwrap();
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(128 << 20, 512, 1 << 30).unwrap(),
        )
        .unwrap();
        let owner = command(&workspace, bank, allow_network);
        let actor = RepositoryMaterializer::new(workspace.clone());
        let token = actor.begin_with_command_scope(Some(owner.clone())).unwrap();
        actor.preflight_native(token, []).unwrap();
        Self {
            root,
            actor,
            token,
            owner,
            request: request(&workspace),
        }
    }

    fn patched(contents: &str) -> Self {
        let mut f = Self::new(false);
        let path = f.actor.workspace().as_path().join("version.patch");
        fs::write(&path, contents).unwrap();
        let url = url::Url::from_file_path(path).unwrap();
        let patches = SmallMap::from_iter([(
            OverrideAttributeKey::String(url.as_str().into()),
            sri(PATCH.as_bytes()),
        )]);
        let spec = &mut Arc::make_mut(&mut f.request).repo_spec;
        let attrs = Arc::make_mut(&mut spec.attributes);
        attrs.insert(
            "remote_patches".into(),
            OverrideAttributeValue::Map(Arc::new(patches)),
        );
        attrs.insert("remote_patch_strip".into(), OverrideAttributeValue::Int(1));
        f
    }

    fn acquire(
        &self,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let distdirs =
            ArchiveDistdirPolicy::from_request(self.actor.workspace().as_path(), &["dist".into()])
                .unwrap();
        self.actor.materialize_native_offline_with_distdirs(
            self.token,
            self.request.clone(),
            RepositoryMaterializationGeneration(1),
            &runtime,
            scope,
            &distdirs,
        )
    }

    fn refused(&self, scope: &Arc<SourceServiceScope>, error: SourceServiceError) {
        assert_eq!(
            self.acquire(scope),
            Err(RepositorySessionError::SourceService(error))
        );
        assert!(
            self.actor
                .epoch(self.token)
                .unwrap()
                .entry_for_repository(&self.request.id.canonical_repo)
                .is_none()
        );
    }
}

#[test]
fn offline_archive_miss_and_bad_hash_stop_before_network() {
    for candidate in [None, Some(b"bad hash".as_slice())] {
        let f = Fixture::new(false);
        let path = f.root.path().join("dist/probe.tar.gz");
        match candidate {
            None => fs::remove_file(path).unwrap(),
            Some(bytes) => fs::write(path, bytes).unwrap(),
        }
        f.refused(&f.owner, SourceServiceError::NetworkDisabled);
        assert_eq!(
            f.owner.first_error(),
            Some(SourceServiceError::NetworkDisabled)
        );
        // The distdir attempt and the denied HTTPS attempt both belong to the writer.
        assert_eq!(f.owner.snapshot().source_attempts, 2);
        assert_eq!(
            f.owner.snapshot().transferred_bytes,
            candidate.unwrap_or_default().len() as u64
        );
        f.actor.discard(f.token).unwrap();
    }
}

#[test]
fn offline_archive_distdir_hit_is_charged_verified_and_discarded() {
    assert_distdir_hit(Fixture::new(false), PAYLOAD, 2);
}

#[test]
fn offline_archive_distdir_hit_applies_the_pinned_patch() {
    assert_distdir_hit(Fixture::patched(PATCH), b"patched\n", 3);
}

fn assert_distdir_hit(f: Fixture, payload: &[u8], attempts: u64) {
    let epoch = f.acquire(&f.owner).unwrap();
    let entry = epoch
        .entry_for_repository(&f.request.id.canonical_repo)
        .unwrap();
    assert_eq!(entry.request, f.request);
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        path_policy: RepositoryMaterializationPathPolicy::VerifiedSelectedRegistryArchive,
        ..
    }) = &entry.result
    else {
        panic!("expected a verified archive, got {:?}", entry.result);
    };
    assert_eq!(fs::read(generation_root.join("payload")).unwrap(), payload);
    assert_eq!(
        fs::read(generation_root.join("MODULE.bazel")).unwrap(),
        MODULE
    );
    assert_eq!(f.owner.first_error(), None);
    assert_eq!(f.owner.snapshot().source_attempts, attempts);
    assert!(f.owner.snapshot().decoded_bytes > 0);
    f.actor.discard(f.token).unwrap();
    assert!(!generation_root.exists());
}

#[test]
fn offline_archive_distdir_hit_rejects_corrupt_patch_before_extraction() {
    // Still a valid patch against this archive with the same byte length.
    let f = Fixture::patched(&PATCH.replace("+patched", "+changed"));
    let epoch = f.acquire(&f.owner).unwrap();
    let entry = epoch
        .entry_for_repository(&f.request.id.canonical_repo)
        .unwrap();
    assert!(matches!(
        &entry.result,
        RepositoryMaterializationResult::TransportError {
            generation: RepositoryMaterializationGeneration(1), message,
        } if message.as_str() == "BCR patch SHA-256 SRI mismatch"
    ));
    assert_eq!(f.owner.first_error(), None);
    let counts = f.owner.snapshot();
    assert_eq!(counts.source_attempts, 2); // distdir and patch only
    assert_eq!(counts.decoded_bytes, 0);
    {
        let state = f.actor.state.lock().unwrap();
        assert!(state.active.as_ref().unwrap().provisional_roots.is_empty());
        assert!(state.accepted.is_empty());
    }
    f.actor.discard(f.token).unwrap();
}

#[test]
fn offline_archive_requires_live_exact_offline_writer() {
    let f = Fixture::new(false);
    let other = command(
        f.actor.workspace(),
        f.owner.command_resources().unwrap().clone(),
        false,
    );
    f.refused(&other, SourceServiceError::ForeignScope);
    assert_eq!(other.snapshot().source_attempts, 0);
    f.owner.cancel();
    f.refused(&f.owner, SourceServiceError::Cancelled);
    assert_eq!(f.owner.snapshot().source_attempts, 0);
    f.actor.discard(f.token).unwrap();

    let online = Fixture::new(true);
    online.refused(&online.owner, SourceServiceError::ForeignScope);
    assert_eq!(online.owner.snapshot().source_attempts, 0);
    online.actor.discard(online.token).unwrap();
}
