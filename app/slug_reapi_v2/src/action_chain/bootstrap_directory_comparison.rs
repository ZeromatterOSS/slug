//! Compare named input changes between archived, verified REAPI Directories.

use std::fmt::Write as _;

use serde_json::Value;
use serde_json::json;
use slug_reapi_cache_v2::proto::Digest;
use slug_reapi_cache_v2::proto::DirectoryNode;
use slug_reapi_cache_v2::proto::FileNode;
use slug_reapi_cache_v2::proto::SymlinkNode;

use super::*;

const MAX_FRONTIER: usize = MAX_ACTIONS + MAX_MEMBERS;
const MAX_ARCHIVE: usize =
    MAX_BODY_BYTES as usize + (1 + MAX_READS + MAX_FRONTIER) * (1 + DIGEST_BYTES) + 13;
const MAX_VISITS: usize = 16_384;
const MAX_ROWS: usize = 10;
const MAX_PATH: usize = 512;
const MAX_REPORT: usize = 16 << 10;

fn read_archive(path: &Path, sha256: String) -> WitnessResult<Vec<u8>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_ARCHIVE as u64 {
        return Err("Directory comparison archive exceeds its bound".into());
    }
    let mut bytes = Vec::new();
    file.take(metadata.len() + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err("Directory comparison archive size changed".into());
    }
    ReapiDigest::new(sha256, metadata.len())?
        .verify_bytes(&bytes)
        .map_err(|_| "Directory comparison archive digest mismatch")?;
    Ok(bytes)
}

fn take<'a>(input: &mut &'a [u8], count: usize) -> WitnessResult<&'a [u8]> {
    let (value, rest) = input
        .split_at_checked(count)
        .ok_or("truncated Directory archive")?;
    *input = rest;
    Ok(value)
}

fn read_digest(input: &mut &[u8]) -> WitnessResult<ReapiDigest> {
    let bytes = take(input, DIGEST_BYTES)?;
    let mut hash = String::with_capacity(64);
    for byte in &bytes[..32] {
        write!(hash, "{byte:02x}")?;
    }
    Ok(ReapiDigest::new(
        hash,
        u64::from_le_bytes(bytes[32..].try_into()?),
    )?)
}

struct Archive<'a> {
    bodies: BTreeMap<ReapiDigest, &'a [u8]>,
    frontier: BTreeSet<ReapiDigest>,
}

impl<'a> Archive<'a> {
    fn parse(input: &'a [u8]) -> WitnessResult<Self> {
        let mut input = input
            .strip_prefix(MAGIC)
            .ok_or("invalid Directory archive magic")?;
        if take(&mut input, 1)? != b"S" {
            return Err("missing Directory archive selected root".into());
        }
        let selected = read_digest(&mut input)?;
        let (mut bodies, mut frontier) = (BTreeMap::new(), BTreeSet::new());
        let mut body_bytes = 0;
        loop {
            match take(&mut input, 1)? {
                b"D" => {
                    let digest = read_digest(&mut input)?;
                    if !frontier.is_empty()
                        || bodies.len() == MAX_READS
                        || digest.size_bytes() > MAX_DIRECTORY_BYTES
                        || digest.size_bytes() > MAX_BODY_BYTES - body_bytes
                    {
                        return Err("Directory archive body bounds or order".into());
                    }
                    let bytes = take(&mut input, digest.size_bytes() as usize)?;
                    body_bytes += digest.size_bytes();
                    if bodies.insert(digest, bytes).is_some() {
                        return Err("duplicate Directory archive body".into());
                    }
                }
                b"F" => {
                    let digest = read_digest(&mut input)?;
                    if frontier.len() == MAX_FRONTIER
                        || bodies.contains_key(&digest)
                        || !frontier.insert(digest)
                    {
                        return Err("duplicate or excess Directory archive frontier".into());
                    }
                }
                b"E" => {
                    let missing = u32::from_le_bytes(take(&mut input, 4)?.try_into()?) as usize;
                    if !input.is_empty()
                        || missing > frontier.len()
                        || (!bodies.contains_key(&selected)
                            && (!frontier.contains(&selected) || missing == 0))
                    {
                        return Err("inconsistent Directory archive footer".into());
                    }
                    return Ok(Self { bodies, frontier });
                }
                _ => return Err("invalid Directory archive record".into()),
            }
        }
    }

    fn directory(&self, digest: &ReapiDigest) -> WitnessResult<Option<Directory>> {
        if let Some(bytes) = self.bodies.get(digest) {
            digest
                .verify_bytes(bytes)
                .map_err(|_| "Directory archive body digest mismatch")?;
            return Ok(Some(Directory::decode(*bytes)?));
        }
        if !self.frontier.contains(digest) {
            return Err("Directory archive omitted a referenced digest and its frontier".into());
        }
        Ok(None)
    }
}

#[derive(PartialEq)]
enum Entry<'a> {
    File(&'a FileNode),
    Directory(&'a DirectoryNode),
    Symlink(&'a SymlinkNode),
}

impl Entry<'_> {
    fn description(&self) -> WitnessResult<Value> {
        Ok(match self {
            Self::File(node) => json!({
                "kind": "file", "digest": node_digest(node.digest.as_ref())?.to_string(),
                "executable": node.is_executable,
            }),
            Self::Directory(node) => json!({
                "kind": "directory", "digest": node_digest(node.digest.as_ref())?.to_string(),
            }),
            Self::Symlink(node) => json!({
                "kind": "symlink", "target_digest": ReapiDigest::of_bytes(node.target.as_bytes()).to_string(),
            }),
        })
    }
}

fn node_digest(digest: Option<&Digest>) -> WitnessResult<ReapiDigest> {
    Ok(from_proto(digest.ok_or("missing Directory node digest")?)?)
}

fn entries(directory: &Directory) -> WitnessResult<BTreeMap<&str, Entry<'_>>> {
    if !directory
        .files
        .windows(2)
        .all(|pair| pair[0].name < pair[1].name)
        || !directory
            .directories
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name)
        || !directory
            .symlinks
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name)
    {
        return Err("Directory archive entry order is not canonical".into());
    }
    let mut entries = BTreeMap::new();
    for (name, node) in directory
        .files
        .iter()
        .map(|node| (&node.name, Entry::File(node)))
        .chain(
            directory
                .directories
                .iter()
                .map(|node| (&node.name, Entry::Directory(node))),
        )
        .chain(
            directory
                .symlinks
                .iter()
                .map(|node| (&node.name, Entry::Symlink(node))),
        )
    {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains(['/', '\0'])
            || entries.insert(name.as_str(), node).is_some()
        {
            return Err("invalid or duplicate Directory entry name".into());
        }
    }
    Ok(entries)
}

#[derive(Default)]
struct Difference {
    rows: Vec<Value>,
    visits: usize,
    decoded_bytes: u64,
    truncated: bool,
}

impl Difference {
    fn admit(&mut self, count: usize) -> bool {
        if self.rows.len() == MAX_ROWS || count > MAX_VISITS - self.visits {
            self.truncated = true;
            return false;
        }
        self.visits += count;
        true
    }

    fn compare(
        &mut self,
        archives: [&Archive<'_>; 2],
        roots: [&ReapiDigest; 2],
        path: &str,
        depth: usize,
    ) -> WitnessResult<()> {
        if roots[0] == roots[1] {
            return Ok(());
        }
        if self.truncated || !self.admit(1) || depth == MAX_SELECTED_DEPTH {
            self.truncated = true;
            return Ok(());
        }
        let bytes = archives
            .iter()
            .zip(roots)
            .map(|(archive, root)| {
                archive
                    .bodies
                    .get(root)
                    .map_or(0, |bytes| bytes.len() as u64)
            })
            .sum::<u64>();
        if bytes > 2 * MAX_BODY_BYTES - self.decoded_bytes {
            self.truncated = true;
            return Ok(());
        }
        self.decoded_bytes += bytes;
        let first = archives[0].directory(roots[0])?;
        let second = archives[1].directory(roots[1])?;
        let (Some(first), Some(second)) = (&first, &second) else {
            self.rows.push(json!({
                "path": path, "change": "uncaptured",
                "first": roots[0].to_string(), "second": roots[1].to_string(),
                "missing_first": first.is_none(), "missing_second": second.is_none(),
            }));
            return Ok(());
        };
        if first == second || first.node_properties != second.node_properties {
            self.rows.push(json!({
                "path": path,
                "change": if first == second { "directory_encoding" } else { "directory_metadata" },
                "first": roots[0].to_string(), "second": roots[1].to_string(),
            }));
        }
        let members =
            |value: &Directory| value.files.len() + value.directories.len() + value.symlinks.len();
        if !self.admit(members(first) + members(second)) {
            return Ok(());
        }
        let first = entries(first)?;
        let second = entries(second)?;
        for name in first
            .keys()
            .chain(second.keys())
            .copied()
            .collect::<BTreeSet<_>>()
        {
            let pair = [first.get(name), second.get(name)];
            if pair[0] == pair[1] {
                continue;
            }
            if self.truncated || !self.admit(0) || path.len() + name.len() + 1 > MAX_PATH {
                self.truncated = true;
                break;
            }
            let path = if path.is_empty() {
                name.to_owned()
            } else {
                format!("{path}/{name}")
            };
            if let [
                Some(Entry::Directory(first)),
                Some(Entry::Directory(second)),
            ] = pair
            {
                let first = node_digest(first.digest.as_ref())?;
                let second = node_digest(second.digest.as_ref())?;
                self.compare(archives, [&first, &second], &path, depth + 1)?;
            } else {
                let describe = |node: Option<&Entry<'_>>| -> WitnessResult<Option<Value>> {
                    node.map(Entry::description).transpose()
                };
                let (first, second) = (describe(pair[0])?, describe(pair[1])?);
                self.rows.push(json!({
                    "path": path,
                    "change": if first == second { "entry_metadata" } else { "entry" },
                    "first": first, "second": second,
                }));
            }
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires two captured bootstrap Directory archives"]
fn nativelink_bootstrap_compare_directories() -> WitnessResult<()> {
    let left =
        std::env::var_os("SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST").ok_or("missing first archive")?;
    let right =
        std::env::var_os("SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND").ok_or("missing second archive")?;
    let left_root = ReapiDigest::parse(&std::env::var("SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST_ROOT")?)?;
    let right_root =
        ReapiDigest::parse(&std::env::var("SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND_ROOT")?)?;
    let left = read_archive(
        Path::new(&left),
        std::env::var("SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST_SHA256")?,
    )?;
    let right = read_archive(
        Path::new(&right),
        std::env::var("SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND_SHA256")?,
    )?;
    let mut result = Difference::default();
    result.compare(
        [&Archive::parse(&left)?, &Archive::parse(&right)?],
        [&left_root, &right_root],
        "",
        0,
    )?;
    let mut report = json!({
        "first_root": left_root.to_string(), "second_root": right_root.to_string(),
        "rows": result.rows, "visits": result.visits, "decoded_bytes": result.decoded_bytes,
        "truncated": result.truncated,
    });
    loop {
        let encoded = report.to_string();
        if encoded.len() <= MAX_REPORT {
            println!("\nslug_directory_comparison={encoded}");
            break;
        }
        report["rows"]
            .as_array_mut()
            .expect("comparison rows")
            .pop()
            .ok_or("Directory comparison report size limit")?;
        report["truncated"] = Value::Bool(true);
    }
    Ok(())
}

#[test]
#[ignore = "requires a live supervised local NativeLink CAS"]
fn nativelink_directory_capture_verifies_bodies_and_frontier() -> WitnessResult<()> {
    use slug_reapi_cache_v2::cache_client::to_proto;

    let endpoint = loopback_endpoint(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")?)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            let client = CacheClient::new(
                endpoint.clone().connect().await?,
                String::new(),
                TransferPolicy::default(),
            )?;
            let leaf = ReapiDigest::of_bytes(b"bootstrap witness file outside the archive");
            let missing = ReapiDigest::of_bytes(b"bootstrap witness uncaptured directory");
            let root = Directory {
                files: vec![FileNode {
                    name: "input".to_owned(),
                    digest: Some(to_proto(&leaf)),
                    ..Default::default()
                }],
                directories: vec![DirectoryNode {
                    name: "uncaptured".to_owned(),
                    digest: Some(to_proto(&missing)),
                }],
                ..Default::default()
            };
            let body = root.encode_to_vec();
            let digest = ReapiDigest::of_bytes(&body);
            client
                .upload_reader_verified(&digest, body.as_slice())
                .await?;
            let mut bytes = Vec::new();
            let summary = capture(
                endpoint,
                &[digest.clone(), missing.clone()],
                &mut bytes,
                tokio::time::Instant::now() + Duration::from_secs(12),
            )
            .await?;
            assert_eq!(summary["verified_directories"], 1);
            assert_eq!(summary["selected_missing"], 1);
            assert_eq!(summary["missing_roots"], 1);
            let archive = Archive::parse(&bytes)?;
            assert_eq!(archive.directory(&digest)?, Some(root));
            assert_eq!(archive.directory(&missing)?, None);
            assert!(archive.directory(&leaf).is_err());
            Ok(())
        })
        .await?
    })
}

#[test]
fn directory_difference_retains_named_file_and_missing_branch() -> WitnessResult<()> {
    use slug_reapi_cache_v2::cache_client::to_proto;
    fn pack(root: &ReapiDigest, body: &[u8], uncaptured: &ReapiDigest) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        tagged_digest(&mut out, b'S', root).unwrap();
        tagged_digest(&mut out, b'D', root).unwrap();
        out.extend_from_slice(body);
        tagged_digest(&mut out, b'F', uncaptured).unwrap();
        out.extend_from_slice(b"E\x01\0\0\0");
        out
    }
    let mut roots = Vec::new();
    let mut packs = Vec::new();
    for content in [b"first".as_slice(), b"second".as_slice()] {
        let digest = ReapiDigest::of_bytes(content);
        let directory = Directory {
            files: vec![FileNode {
                name: "input".to_owned(),
                digest: Some(to_proto(&digest)),
                ..Default::default()
            }],
            directories: vec![DirectoryNode {
                name: "subdir".to_owned(),
                digest: Some(to_proto(&digest)),
            }],
            ..Default::default()
        };
        let bytes = directory.encode_to_vec();
        let root = ReapiDigest::of_bytes(&bytes);
        packs.push(pack(&root, &bytes, &digest));
        roots.push(root);
    }
    let mut diff = Difference::default();
    diff.compare(
        [&Archive::parse(&packs[0])?, &Archive::parse(&packs[1])?],
        [&roots[0], &roots[1]],
        "",
        0,
    )?;
    assert_eq!(diff.rows.len(), 2);
    assert_eq!(diff.rows[0]["path"], "input");
    assert_eq!(diff.rows[0]["first"]["kind"], "file");
    assert_eq!(diff.rows[1]["path"], "subdir");
    assert_eq!(diff.rows[1]["change"], "uncaptured");
    assert_eq!(diff.rows[1]["missing_first"], true);
    assert!(!diff.truncated);
    packs[0][MAGIC.len() + (1 + DIGEST_BYTES) * 2] ^= 1;
    assert!(Archive::parse(&packs[0])?.directory(&roots[0]).is_err());
    Ok(())
}
