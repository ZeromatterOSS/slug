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
    let mut queue = VecDeque::from([(selected.clone(), 0)]);
    let mut visited = BTreeSet::new();
    while let Some((digest, depth)) = queue.pop_front() {
        if !visited.insert(digest.clone()) {
            continue;
        }
        if depth == MAX_SELECTED_DEPTH {
            break;
        }
        // The queue cannot borrow the map while observation inserts new nodes.
        found
            .observe(&client, &digest, MAX_BODY_BYTES, archive)
            .await?;
        if let Some(children) = found.children.get(&digest) {
            queue.extend(children.iter().cloned().map(|child| (child, depth + 1)));
        }
    }
    let frontier = found.frontier(roots);
    for missing in &frontier {
        tagged_digest(archive, b'F', missing)?;
    }
    let selected_missing = found.selected_missing(selected);
    archive.write_all(b"E")?;
    archive.write_all(&selected_missing.to_le_bytes())?;
    Ok(serde_json::json!({
        "verified_directories": found.children.len(),
        "frontier": frontier.len(),
        "roots": roots.len(),
        "missing_roots": roots.iter().filter(|root| frontier.contains(*root)).count(),
        "selected_root": selected.to_string(),
        "selected_missing": selected_missing,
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
        tokio::time::timeout(
            Duration::from_secs(90),
            capture(endpoint, &roots, &mut archive),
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
    let missing = ReapiDigest::of_bytes(b"missing");
    let mut found = VerifiedDirectories::default();
    found
        .children
        .insert(selected.clone(), vec![shared.clone(), shared.clone()]);
    found.children.insert(shared, vec![missing.clone()]);
    assert_eq!(found.selected_missing(&selected), 1);
    assert_eq!(
        found.frontier(&[selected, other.clone()]),
        BTreeSet::from([other, missing]),
    );
}
