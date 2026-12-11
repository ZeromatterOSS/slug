//! Diagnostic archive of verified input Directory messages, without file blobs.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::io::BufWriter;

use slug_reapi_cache_v2::proto::Directory;

use super::*;

#[path = "bootstrap_directory_comparison.rs"]
mod comparison;

const MAGIC: &[u8] = b"SLUGDIR1";
const MAX_BODY_BYTES: u64 = 16 << 20;
const MAX_DIRECTORY_BYTES: u64 = 256 << 10;
const MAX_READS: usize = 8_192;
const MAX_MEMBERS: usize = 65_536;
const MAX_SELECTED_DEPTH: usize = 64;

fn request(path: &Path) -> WitnessResult<Vec<ReapiDigest>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_REQUEST_BYTES as u64 {
        return Err("invalid Directory witness request".into());
    }
    let mut bytes = String::new();
    file.take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_string(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err("Directory witness request size changed".into());
    }
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    for line in bytes.split_terminator('\n') {
        let digest = ReapiDigest::parse(line)?;
        if roots.len() == MAX_ACTIONS || digest.to_string() != line || !seen.insert(digest.clone())
        {
            return Err("noncanonical or duplicate Directory witness root".into());
        }
        roots.push(digest);
    }
    if roots.is_empty() {
        return Err("Directory witness requires a selected root".into());
    }
    Ok(roots)
}

#[derive(Default)]
struct VerifiedDirectories {
    children: BTreeMap<ReapiDigest, Vec<ReapiDigest>>,
    attempted: BTreeSet<ReapiDigest>,
    read_bytes: u64,
    members: usize,
}

impl VerifiedDirectories {
    async fn observe(
        &mut self,
        client: &CacheClient,
        digest: &ReapiDigest,
        byte_limit: u64,
        archive: &mut impl Write,
    ) -> WitnessResult<()> {
        let size = digest.size_bytes();
        if self.attempted.len() == MAX_READS
            || self.members == MAX_MEMBERS
            || size > MAX_DIRECTORY_BYTES
            || size > byte_limit.saturating_sub(self.read_bytes)
            || !self.attempted.insert(digest.clone())
        {
            return Ok(());
        }
        self.read_bytes += size;
        let mut body = Vec::with_capacity(size as usize);
        match client
            .read_blob_verified(digest, |chunk| {
                body.extend_from_slice(chunk);
                Ok(())
            })
            .await
        {
            Ok(()) => {}
            Err(CacheError::MissingBlob { .. }) => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        let raw = Directory::decode(body.as_slice())?;
        let members = raw.files.len() + raw.directories.len() + raw.symlinks.len();
        if members > MAX_MEMBERS - self.members {
            self.members = MAX_MEMBERS;
            return Ok(());
        }
        self.members += members;
        let children = raw
            .directories
            .iter()
            .map(|node| {
                let digest = node
                    .digest
                    .as_ref()
                    .ok_or("missing child Directory digest")?;
                Ok(from_proto(digest)?)
            })
            .collect::<WitnessResult<Vec<_>>>()?;
        tagged_digest(archive, b'D', digest)?;
        archive.write_all(&body)?;
        self.children.insert(digest.clone(), children);
        Ok(())
    }

    async fn expand(
        &mut self,
        client: &CacheClient,
        roots: &[ReapiDigest],
        archive: &mut impl Write,
    ) -> WitnessResult<()> {
        let mut queue: VecDeque<_> = roots.iter().cloned().map(|digest| (digest, 0)).collect();
        let mut queued: BTreeSet<_> = roots.iter().cloned().collect();
        while let Some((digest, depth)) = queue.pop_front() {
            if depth == MAX_SELECTED_DEPTH {
                break;
            }
            self.observe(client, &digest, MAX_BODY_BYTES, archive)
                .await?;
            if let Some(children) = self.children.get(&digest) {
                for child in children {
                    if queued.insert(child.clone()) {
                        queue.push_back((child.clone(), depth + 1));
                    }
                }
            }
        }
        Ok(())
    }

    fn frontier(&self, roots: &[ReapiDigest]) -> BTreeSet<ReapiDigest> {
        roots
            .iter()
            .chain(self.children.values().flatten())
            .filter(|digest| !self.children.contains_key(*digest))
            .cloned()
            .collect()
    }

    fn selected_missing(&self, root: &ReapiDigest) -> u32 {
        let mut pending = vec![root];
        let mut seen = BTreeSet::new();
        let mut missing = 0;
        while let Some(digest) = pending.pop() {
            if seen.insert(digest) {
                match self.children.get(digest) {
                    Some(children) => pending.extend(children),
                    None => missing += 1,
                }
            }
        }
        missing
    }
}

fn tagged_digest(archive: &mut impl Write, tag: u8, digest: &ReapiDigest) -> std::io::Result<()> {
    let mut record = [tag; DIGEST_BYTES + 1];
    write_digest(&mut record[1..], digest);
    archive.write_all(&record)
}

async fn capture(
    endpoint: Endpoint,
    roots: &[ReapiDigest],
    archive: &mut impl Write,
    optional_deadline: tokio::time::Instant,
) -> WitnessResult<serde_json::Value> {
    let client = CacheClient::new(
        endpoint.connect().await?,
        String::new(),
        TransferPolicy::default(),
    )?;
    let selected = &roots[0];
    archive.write_all(MAGIC)?;
    tagged_digest(archive, b'S', selected)?;
    let mut found = VerifiedDirectories::default();
    // Give every distinct producer root a shallow read before expanding the
    // requested executable's input tree. Keep half the bytes for that walk.
    for root in roots {
        found
            .observe(&client, root, MAX_BODY_BYTES / 2, archive)
            .await?;
    }
    found.expand(&client, &roots[..1], archive).await?;
    let selected_phase_directories = found.children.len();
    // Only CAS reads await in observe. A cancelled read leaves an attempted
    // digest on the frontier. Verified records are appended synchronously.
    let other_walk_timed_out = if roots.len() == 1 {
        false
    } else if tokio::time::Instant::now() >= optional_deadline {
        true
    } else {
        match tokio::time::timeout_at(
            optional_deadline,
            found.expand(&client, &roots[1..], archive),
        )
        .await
        {
            Ok(result) => {
                result?;
                false
            }
            Err(_) => true,
        }
    };
    let frontier = found.frontier(roots);
    for missing in &frontier {
        tagged_digest(archive, b'F', missing)?;
    }
    let selected_missing = found.selected_missing(selected);
    // Every absent child encountered by the selected walk is also in the
    // all-roots frontier. Count shared digests on the selected side once.
    let other_frontier = frontier.len() - selected_missing as usize;
    archive.write_all(b"E")?;
    archive.write_all(&selected_missing.to_le_bytes())?;
    Ok(serde_json::json!({
        "verified_directories": found.children.len(),
        "frontier": frontier.len(),
        "roots": roots.len(),
        "missing_roots": roots.iter().filter(|root| frontier.contains(*root)).count(),
        "selected_root": selected.to_string(),
        "selected_missing": selected_missing,
        "other_frontier": other_frontier,
        "other_walk_directories": found.children.len() - selected_phase_directories,
        "other_walk_timed_out": other_walk_timed_out,
    }))
}

#[test]
#[ignore = "requires verified Action component roots and a live supervised local NativeLink CAS"]
fn nativelink_bootstrap_directory_witness() -> WitnessResult<()> {
    let input = std::env::var_os("SLUG_V2_BOOTSTRAP_DIRECTORY_ROOTS").ok_or("missing roots")?;
    let output =
        std::env::var_os("SLUG_V2_BOOTSTRAP_DIRECTORY_WITNESS").ok_or("missing witness")?;
    let roots = request(Path::new(&input))?;
    let endpoint = loopback_endpoint(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")?)?;
    let mut archive = BufWriter::new(
        File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(output)?,
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let summary = runtime.block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
        // Leave time to write the complete frontier after optional CAS reads.
        let optional_deadline = deadline - Duration::from_secs(2);
        tokio::time::timeout_at(
            deadline,
            capture(endpoint, &roots, &mut archive, optional_deadline),
        )
        .await?
    })?;
    archive.flush()?;
    println!("\nslug_directory_witness={summary}");
    Ok(())
}

#[test]
fn directory_witness_frontier_counts_shared_children_once() {
    let selected = ReapiDigest::of_bytes(b"selected");
    let shared = ReapiDigest::of_bytes(b"shared");
    let other = ReapiDigest::of_bytes(b"other root");
    let other_child = ReapiDigest::of_bytes(b"other uncaptured child");
    let missing = ReapiDigest::of_bytes(b"missing");
    let mut found = VerifiedDirectories::default();
    found
        .children
        .insert(selected.clone(), vec![shared.clone(), shared.clone()]);
    found.children.insert(shared, vec![missing.clone()]);
    let roots = [selected.clone(), other.clone()];
    assert_eq!(
        found.frontier(&roots),
        BTreeSet::from([other.clone(), missing.clone()]),
    );
    found
        .children
        .insert(other, vec![missing.clone(), other_child.clone()]);
    let frontier = found.frontier(&roots);
    let selected_missing = found.selected_missing(&selected) as usize;
    assert_eq!(selected_missing, 1);
    assert_eq!(frontier, BTreeSet::from([missing, other_child]));
    assert_eq!(frontier.len() - selected_missing, 1);
}

#[test]
#[ignore = "requires a live supervised local NativeLink CAS"]
fn nativelink_directory_witness_expands_other_roots_within_its_deadline() -> WitnessResult<()> {
    use crate::InputTreeEntryKind;
    use crate::ReapiInputTree;
    use crate::ReapiInputTreeEntry;

    let tree = |file: &[u8]| {
        ReapiInputTree::from_entries_and_directories(
            [ReapiInputTreeEntry::new(
                "bazel-out/config/bin/pkg/input",
                ReapiDigest::of_bytes(file),
                InputTreeEntryKind::Input,
            )],
            [],
        )
    };
    let selected = tree(b"selected leaf")?;
    let other = tree(b"other leaf")?;
    let roots = [selected.root_digest().clone(), other.root_digest().clone()];
    let endpoint = loopback_endpoint(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")?)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = CacheClient::new(
                endpoint.clone().connect().await?,
                String::new(),
                TransferPolicy::default(),
            )?;
            for blob in selected
                .directory_blobs()
                .iter()
                .chain(other.directory_blobs())
            {
                client
                    .upload_reader_verified(blob.digest(), blob.data())
                    .await?;
            }
            let mut selected_only = Vec::new();
            let summary = capture(
                endpoint.clone(),
                &roots,
                &mut selected_only,
                tokio::time::Instant::now(),
            )
            .await?;
            assert_eq!(summary["selected_missing"], 0);
            assert_eq!(summary["other_frontier"], 1);
            assert_eq!(summary["other_walk_directories"], 0);
            assert_eq!(summary["other_walk_timed_out"], true);

            let mut archive = Vec::new();
            let summary = capture(
                endpoint,
                &roots,
                &mut archive,
                tokio::time::Instant::now() + Duration::from_secs(5),
            )
            .await?;
            assert_eq!(summary["selected_missing"], 0);
            assert_eq!(summary["other_frontier"], 0);
            assert_eq!(summary["other_walk_directories"], 4);
            assert_eq!(summary["other_walk_timed_out"], false);
            assert!(archive.len() > selected_only.len());
            Ok(())
        })
}
