//! Read-only REAPI Action evidence for two independently retired bootstrap stores.

use std::fs::File;
use std::io::Read;
use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use prost::Message;
use slug_reapi_cache_v2::CacheClient;
use slug_reapi_cache_v2::CacheError;
use slug_reapi_cache_v2::ReapiDigest;
use slug_reapi_cache_v2::TransferPolicy;
use slug_reapi_cache_v2::cache_client::from_proto;
use slug_reapi_cache_v2::proto::Action;
use tonic::transport::Endpoint;

#[path = "bootstrap_directory_witness.rs"]
mod directories;
#[path = "bootstrap_parameter_witness.rs"]
mod parameter;

const MAX_ACTIONS: usize = 4096;
const MAX_REQUEST_BYTES: usize = MAX_ACTIONS * 85;
const MAX_ACTION_BYTES: u64 = 4 * 1024;
const DIGEST_BYTES: usize = 32 + 8;
const ROW_BYTES: usize = 2 * DIGEST_BYTES;

type WitnessResult<T> = Result<T, Box<dyn std::error::Error>>;

fn read_request(path: &Path) -> WitnessResult<Vec<ReapiDigest>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_REQUEST_BYTES as u64 {
        return Err("invalid bootstrap Action request file".into());
    }
    let mut input = String::with_capacity(metadata.len() as usize + 1);
    file.take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_string(&mut input)?;
    if input.len() as u64 != metadata.len() {
        return Err("bootstrap Action request file changed size".into());
    }
    parse_request(&input)
}

fn parse_request(input: &str) -> WitnessResult<Vec<ReapiDigest>> {
    let rows = input.strip_suffix('\n').unwrap_or(input).split('\n');
    let count = rows.clone().count();
    if input.is_empty() || input.len() > MAX_REQUEST_BYTES || count > MAX_ACTIONS {
        return Err("bootstrap Action request exceeds its bounds".into());
    }
    let mut actions = Vec::with_capacity(count);
    for row in rows {
        let (hash, size) = row.split_once('/').ok_or("missing bootstrap Action size")?;
        if size.starts_with('0') || !size.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("noncanonical bootstrap Action size".into());
        }
        let size = size.parse()?;
        if !(1..=MAX_ACTION_BYTES).contains(&size) {
            return Err("bootstrap Action size exceeds its bounds".into());
        }
        actions.push(ReapiDigest::new(hash, size)?);
    }
    Ok(actions)
}

fn loopback_endpoint(uri: &str) -> WitnessResult<Endpoint> {
    let address: SocketAddr = uri
        .strip_prefix("grpc://")
        .ok_or("expected a grpc:// loopback NativeLink endpoint")?
        .parse()?;
    if !address.ip().is_loopback() || address.port() == 0 {
        return Err("expected a nonzero loopback NativeLink endpoint".into());
    }
    Ok(Endpoint::from_shared(format!("http://{address}"))?.connect_timeout(Duration::from_secs(5)))
}

fn write_digest(dest: &mut [u8], digest: &ReapiDigest) {
    for (index, byte) in dest[..32].iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest.hash()[index * 2..index * 2 + 2], 16)
            .expect("validated REAPI hash");
    }
    dest[32..].copy_from_slice(&digest.size_bytes().to_le_bytes());
}

fn component_row(bytes: &[u8]) -> WitnessResult<[u8; ROW_BYTES]> {
    let action = Action::decode(bytes)?;
    let command = from_proto(
        action
            .command_digest
            .as_ref()
            .ok_or("missing Command digest")?,
    )?;
    let root = from_proto(
        action
            .input_root_digest
            .as_ref()
            .ok_or("missing input-root digest")?,
    )?;
    let mut row = [0; ROW_BYTES];
    write_digest(&mut row[..DIGEST_BYTES], &command);
    write_digest(&mut row[DIGEST_BYTES..], &root);
    Ok(row)
}

async fn capture_rows(endpoint: Endpoint, actions: &[ReapiDigest]) -> WitnessResult<Vec<u8>> {
    let client = CacheClient::new(
        endpoint.connect().await?,
        String::new(),
        TransferPolicy::default(),
    )?;
    let mut rows = Vec::with_capacity(actions.len() * ROW_BYTES);
    let mut bytes = Vec::with_capacity(MAX_ACTION_BYTES as usize);
    for digest in actions {
        bytes.clear();
        client
            .read_blob_verified(digest, |chunk| {
                if chunk.len() > MAX_ACTION_BYTES as usize - bytes.len() {
                    return Err(CacheError::Sink(
                        "bootstrap Action body exceeds its bounds".into(),
                    ));
                }
                bytes.extend_from_slice(chunk);
                Ok(())
            })
            .await?;
        rows.extend_from_slice(&component_row(&bytes)?);
    }
    Ok(rows)
}

#[test]
#[ignore = "requires cold bootstrap Action digests and a live supervised local NativeLink CAS"]
fn nativelink_bootstrap_action_components() -> WitnessResult<()> {
    let request = std::env::var_os("SLUG_V2_BOOTSTRAP_ACTIONS").ok_or("missing Action request")?;
    let output = std::env::var_os("SLUG_V2_BOOTSTRAP_ACTION_COMPONENTS")
        .ok_or("missing component output")?;
    let actions = read_request(Path::new(&request))?;
    let endpoint = loopback_endpoint(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")?)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let rows = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(90), capture_rows(endpoint, &actions)).await?
    })?;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(output)?
        .write_all(&rows)?;
    Ok(())
}

#[test]
fn bootstrap_action_request_checks_bounds_without_losing_occurrences() {
    let first = format!("{}/1\n", "01".repeat(32));
    let second = format!("{}/4096\n", "02".repeat(32));
    let ordered = parse_request(&format!("{first}{second}{first}")).unwrap();
    assert_eq!(ordered[0], ordered[2]);
    assert_ne!(ordered[0], ordered[1]);
    assert_eq!(
        parse_request(&second.repeat(MAX_ACTIONS)).unwrap().len(),
        MAX_ACTIONS
    );
    assert!(parse_request(&first.repeat(MAX_ACTIONS + 1)).is_err());
    for size in ["", "0", "01", "+1", "4097", "1/2", "1\r"] {
        assert!(parse_request(&format!("{}/{size}", "01".repeat(32))).is_err());
    }
    assert!(parse_request(&format!("{first}\n")).is_err());
    assert!(parse_request(&"f".repeat(MAX_REQUEST_BYTES + 1)).is_err());
    assert!(loopback_endpoint("grpc://127.0.0.1:1234").is_ok());
    assert!(loopback_endpoint("grpc://127.0.0.1:0").is_err());
    assert!(loopback_endpoint("grpc://192.0.2.1:1234").is_err());
    assert!(loopback_endpoint("grpc://localhost:1234").is_err());
}

#[test]
fn bootstrap_action_component_row_checks_complete_digests() {
    use slug_reapi_cache_v2::proto::Digest;

    let mut action = Action {
        command_digest: Some(Digest {
            hash: "ab".repeat(32),
            size_bytes: 0x0102_0304,
        }),
        input_root_digest: Some(Digest {
            hash: "cd".repeat(32),
            size_bytes: 0,
        }),
        ..Default::default()
    };
    let row = component_row(&action.encode_to_vec()).unwrap();
    assert_eq!(row[..32], [0xab; 32]);
    assert_eq!(row[32..40], [4, 3, 2, 1, 0, 0, 0, 0]);
    assert_eq!(row[40..72], [0xcd; 32]);
    assert_eq!(row[72..], [0; 8]);
    action.input_root_digest.as_mut().unwrap().size_bytes = -1;
    assert!(component_row(&action.encode_to_vec()).is_err());
    action.input_root_digest = None;
    assert!(component_row(&action.encode_to_vec()).is_err());
    assert!(component_row(&[0xff]).is_err());
}

#[test]
#[ignore = "requires a live supervised local NativeLink CAS"]
fn nativelink_bootstrap_action_components_preserve_verified_occurrences() -> WitnessResult<()> {
    use slug_reapi_cache_v2::cache_client::to_proto;

    let endpoint = loopback_endpoint(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT")?)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let command = ReapiDigest::of_bytes(b"test command");
    let first_root = ReapiDigest::of_bytes(b"");
    let second_root = ReapiDigest::of_bytes(b"test input root");
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            let client = CacheClient::new(
                endpoint.connect().await?,
                String::new(),
                TransferPolicy::default(),
            )?;
            let mut digests = Vec::new();
            for input_root in [&first_root, &second_root] {
                let action = Action {
                    command_digest: Some(to_proto(&command)),
                    input_root_digest: Some(to_proto(input_root)),
                    ..Default::default()
                }
                .encode_to_vec();
                let digest = ReapiDigest::of_bytes(&action);
                client
                    .upload_reader_verified(&digest, action.as_slice())
                    .await?;
                digests.push(digest);
            }
            let rows = capture_rows(
                endpoint.clone(),
                &[digests[0].clone(), digests[1].clone(), digests[0].clone()],
            )
            .await?;
            assert_eq!(rows.len(), 3 * ROW_BYTES);
            assert_eq!(rows[..ROW_BYTES], rows[2 * ROW_BYTES..]);
            assert_eq!(
                rows[..DIGEST_BYTES],
                rows[ROW_BYTES..ROW_BYTES + DIGEST_BYTES]
            );
            assert_ne!(
                rows[DIGEST_BYTES..ROW_BYTES],
                rows[ROW_BYTES + DIGEST_BYTES..2 * ROW_BYTES]
            );
            let missing = ReapiDigest::of_bytes(b"absent bootstrap witness Action");
            assert!(
                capture_rows(endpoint, &[digests[0].clone(), missing])
                    .await
                    .is_err()
            );
            Ok(())
        })
        .await?
    })
}
