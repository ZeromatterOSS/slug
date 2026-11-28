//! Bounded, ordered CAS verification for one action's complete input closure.
use std::collections::BTreeSet;
use std::future::Future;
use std::io;

use prost::Message;
use sha2::Digest as _;
use sha2::Sha256;

use super::CacheClient;
use super::CacheError;
use super::ReapiDigest;
use super::consume_chunk;
use super::from_proto;
use super::proto;
use super::read_response_data;
#[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
use super::readback_probe::Phase;
#[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
use super::readback_probe::ReadTiming;
#[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
use super::readback_probe::ReadbackPlan;
#[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
use super::readback_probe::ReadbackProbe;
#[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
use super::readback_probe::digest_row;
use super::to_proto;
use super::verify_download;

const MAX_WIRE_BYTES: usize = 1024 * 1024;
const MAX_BATCH_DIGESTS: usize = 64;
const DIGEST_OVERHEAD: usize = 256;
// Covers the instance field tag and the largest possible encoded length.
const INSTANCE_OVERHEAD: usize = 16;

struct BatchLimits {
    response_bytes: u64,
    count: usize,
}

impl BatchLimits {
    fn new(batch_bytes: usize, instance_name_bytes: usize) -> Self {
        Self {
            // The negotiated cap describes total blob bytes. Including each
            // successful response envelope is conservative for both limits.
            response_bytes: batch_bytes.min(MAX_WIRE_BYTES) as u64,
            count: MAX_BATCH_DIGESTS.min(
                MAX_WIRE_BYTES
                    .saturating_sub(instance_name_bytes.saturating_add(INSTANCE_OVERHEAD))
                    / DIGEST_OVERHEAD,
            ),
        }
    }

    fn batches(&self, digest: &ReapiDigest) -> bool {
        self.count != 0 && digest_budget(digest) <= self.response_bytes
    }

    fn prepare_group<'a>(
        &self,
        remaining: impl Iterator<Item = &'a ReapiDigest>,
        group: &mut Vec<&'a ReapiDigest>,
        check_active: &mut impl FnMut() -> io::Result<()>,
    ) -> Result<usize, CacheError> {
        group.clear();
        let mut bytes_left = self.response_bytes;
        for digest in remaining {
            if group.len() == self.count {
                break;
            }
            let bytes = digest_budget(digest);
            if bytes > self.response_bytes {
                active(check_active)?;
                continue;
            }
            let Some(left) = bytes_left.checked_sub(bytes) else {
                break;
            };
            group.push(digest);
            bytes_left = left;
        }
        Ok((self.response_bytes - bytes_left) as usize)
    }
}

fn digest_budget(digest: &ReapiDigest) -> u64 {
    digest.size_bytes().saturating_add(DIGEST_OVERHEAD as u64)
}

impl CacheClient {
    #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
    pub fn readback_probe_plan(&self, required: &BTreeSet<ReapiDigest>) -> ReadbackPlan {
        let limits = BatchLimits::new(self.policy.max_batch_bytes, self.instance_name.len());
        let mut remaining = required.iter();
        let mut group = Vec::with_capacity(limits.count.min(required.len()));
        let mut last_batched = None;
        let mut required_counts = [[0; 2]; 2];
        let mut planned_rpcs = [0; 2];
        let mut fingerprint = Sha256::new();
        fingerprint.update(b"slug-wp425-cas-readback-plan-v1");
        let mut shape = Sha256::new();
        shape.update(b"slug-wp425-cas-group-shape-v1");
        while let Some(digest) = remaining.next() {
            let route = usize::from(!limits.batches(digest));
            required_counts[route][0] += 1;
            required_counts[route][1] += u128::from(digest.size_bytes());
            digest_row(&mut fingerprint, route, digest);
            if route == 1 {
                planned_rpcs[1] += 1;
                shape.update([1]);
                shape.update(1u64.to_be_bytes());
                shape.update(0u64.to_be_bytes());
            } else if last_batched.is_none_or(|last| digest > last) {
                let response_limit = limits
                    .prepare_group(
                        std::iter::once(digest).chain(remaining.clone()),
                        &mut group,
                        &mut || Ok(()),
                    )
                    .expect("census has no effectful scope check");
                last_batched = group.last().copied();
                planned_rpcs[0] += 1;
                shape.update([0]);
                shape.update((group.len() as u64).to_be_bytes());
                shape.update((response_limit as u64).to_be_bytes());
            }
        }
        ReadbackPlan {
            required: required_counts,
            required_sha256: format!("{:x}", fingerprint.finalize()),
            planned_rpcs,
            group_shape_sha256: format!("{:x}", shape.finalize()),
            limits: [limits.response_bytes, limits.count as u64],
        }
    }

    /// Verify this action's complete required closure. Small blobs can be read
    /// ahead of streams, with per-digest failures reported in sorted order.
    pub async fn verify_required_blobs(
        &self,
        required: &BTreeSet<ReapiDigest>,
        check_active: impl FnMut() -> io::Result<()> + Send,
        #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))] probe: Option<
            &mut ReadbackProbe,
        >,
    ) -> Result<(), CacheError> {
        let limits = BatchLimits::new(self.policy.max_batch_bytes, self.instance_name.len());
        verify_required_in_order(
            required,
            limits,
            check_active,
            |group, response_limit| {
                let request = proto::BatchReadBlobsRequest {
                    instance_name: self.instance_name.clone(),
                    digests: group.iter().map(|digest| to_proto(digest)).collect(),
                    ..Default::default()
                };
                self.read_batch(request, response_limit)
            },
            |digest| {
                // Reuse the exact ByteStream path, including when the blob
                // could fit the ordinary uncapped singleton BatchRead.
                self.read_blob_verified_on_route(digest, false, |_| Ok(()))
            },
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            probe,
        )
        .await
    }

    async fn read_batch(
        &self,
        request: proto::BatchReadBlobsRequest,
        response_limit: usize,
    ) -> Result<proto::BatchReadBlobsResponse, CacheError> {
        if request.encoded_len() > MAX_WIRE_BYTES {
            return Err(CacheError::Protocol(
                "BatchReadBlobs request exceeds its wire limit".to_owned(),
            ));
        }
        let mut cas =
            proto::content_addressable_storage_client::ContentAddressableStorageClient::new(
                self.channel.clone(),
            )
            .max_encoding_message_size(MAX_WIRE_BYTES)
            .max_decoding_message_size(response_limit);
        cas.batch_read_blobs(request)
            .await
            .map(tonic::Response::into_inner)
            .map_err(CacheError::Transport)
    }
}

async fn verify_required_in_order<'a, Batch, Stream>(
    required: &'a BTreeSet<ReapiDigest>,
    limits: BatchLimits,
    mut check_active: impl FnMut() -> io::Result<()> + Send,
    mut read_batch: impl FnMut(&[&ReapiDigest], usize) -> Batch + Send,
    mut read_stream: impl FnMut(&'a ReapiDigest) -> Stream + Send,
    #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))] mut probe: Option<
        &mut ReadbackProbe,
    >,
) -> Result<(), CacheError>
where
    Batch: Future<Output = Result<proto::BatchReadBlobsResponse, CacheError>> + Send,
    Stream: Future<Output = Result<(), CacheError>> + Send,
{
    let mut remaining = required.iter();
    let mut group = Vec::with_capacity(limits.count.min(required.len()));
    let mut last_batched = None;
    let mut deferred = None;
    #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
    let mut sorted_position = 0;
    while let Some(digest) = remaining.next() {
        #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
        let first_required = {
            let position = sorted_position;
            sorted_position += 1;
            position
        };
        active(&mut check_active)?;
        if !limits.batches(digest) {
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            if let Some(probe) = probe.as_deref_mut() {
                probe.begin(1, first_required, &[digest]);
                probe.timing().begin(Phase::ByteStreamVerify);
            }
            let result = read_stream(digest).await;
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            if let Some(probe) = probe.as_deref_mut() {
                probe.timing().end();
                if result.is_ok() {
                    let timing = probe.timing();
                    timing.returned = true;
                    timing.verified(digest);
                    probe.finish();
                }
            }
            result?;
            continue;
        }
        if last_batched.is_none_or(|last| digest > last) {
            // Begin at the first uncovered small digest. Every new lookahead
            // advances beyond the previous group and stops at its first nonfit.
            let response_limit = limits.prepare_group(
                std::iter::once(digest).chain(remaining.clone()),
                &mut group,
                &mut check_active,
            )?;
            active(&mut check_active)?;
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            if let Some(probe) = probe.as_deref_mut() {
                probe.begin(0, first_required, &group);
                probe.timing().begin(Phase::BatchRpc);
            }
            let response = read_batch(&group, response_limit).await;
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            if let Some(probe) = probe.as_deref_mut() {
                let timing = probe.timing();
                timing.end();
                timing.returned = response.is_ok();
            }
            let response = response?;
            active(&mut check_active)?;
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            if let Some(probe) = probe.as_deref_mut() {
                probe.timing().begin(Phase::BatchVerify);
            }
            let verification = verify_batch_response(
                &group,
                &response,
                &mut check_active,
                #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
                probe.as_deref_mut().map(ReadbackProbe::timing),
            );
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            if let Some(probe) = probe.as_deref_mut() {
                probe.timing().end();
                if let Ok(failed) = &verification {
                    probe.record_deferred(failed.as_ref().map(|(digest, _)| *digest));
                    probe.finish();
                }
            }
            deferred = verification?;
            last_batched = group.last().copied();
            // Drop all response bytes before the cursor reaches any stream.
        }
        if deferred
            .as_ref()
            .is_some_and(|(failed, _)| *failed == digest)
        {
            return Err(deferred.take().expect("matching deferred failure").1);
        }
    }
    Ok(())
}

fn active(check_active: &mut impl FnMut() -> io::Result<()>) -> Result<(), CacheError> {
    check_active().map_err(|error| CacheError::Source(error.to_string()))
}

type DigestFailure<'a> = (&'a ReapiDigest, CacheError);

fn verify_batch_response<'a>(
    requested: &[&'a ReapiDigest],
    batch: &proto::BatchReadBlobsResponse,
    check_active: &mut impl FnMut() -> io::Result<()>,
    #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))] mut probe: Option<
        &mut ReadTiming,
    >,
) -> Result<Option<DigestFailure<'a>>, CacheError> {
    let incomplete =
        || CacheError::Protocol("BatchReadBlobs omitted or duplicated response".to_owned());
    if batch.responses.len() != requested.len() || requested.len() > MAX_BATCH_DIGESTS {
        return Err(incomplete());
    }
    let mut ordered = [None; MAX_BATCH_DIGESTS];
    for response in &batch.responses {
        let digest = response
            .digest
            .as_ref()
            .ok_or_else(incomplete)
            .and_then(from_proto)?;
        let index = requested
            .binary_search_by(|expected| (*expected).cmp(&digest))
            .map_err(|_| {
                CacheError::Protocol(
                    "BatchReadBlobs returned a different digest or compressor".to_owned(),
                )
            })?;
        if ordered[index].replace(response).is_some() {
            return Err(incomplete());
        }
    }
    for (&digest, response) in requested.iter().zip(ordered) {
        active(check_active)?;
        let response = response.ok_or_else(incomplete)?;
        if let Err(error) = verify_read_response(digest, response) {
            return Ok(Some((digest, error)));
        }
        #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
        if let Some(probe) = probe.as_deref_mut() {
            probe.verified(digest);
        }
    }
    Ok(None)
}

fn verify_read_response(
    digest: &ReapiDigest,
    response: &proto::batch_read_blobs_response::Response,
) -> Result<(), CacheError> {
    let bytes = read_response_data(response)?;
    let mut size = 0;
    let mut hasher = Sha256::new();
    consume_chunk(bytes, digest, &mut size, &mut hasher, &mut |_| Ok(()))?;
    verify_download(digest, size, hasher)
}

#[cfg(test)]
mod tests {
    use std::future::ready;
    use std::sync::Mutex;

    use super::*;

    fn sized_digests(sizes: impl IntoIterator<Item = u64>) -> BTreeSet<ReapiDigest> {
        sizes
            .into_iter()
            .enumerate()
            .map(|(index, size)| ReapiDigest::new(format!("{index:064x}"), size).unwrap())
            .collect()
    }

    #[test]
    fn lookahead_partitions_small_digests_at_exact_caps_without_loss() {
        let inputs = sized_digests([19, 10, 20, 2048, 9, 29, 25]);
        let ordered = inputs.iter().collect::<Vec<_>>();
        let mut group = Vec::new();
        // The first two fit exactly. The next group crosses a stream and
        // also fits exactly. Each eligible nonfit starts the next group.
        let limits = BatchLimits::new(2 * DIGEST_OVERHEAD + 29, 0);
        let mut skipped = 0;
        for (start, expected, bytes) in [
            (0, vec![ordered[0], ordered[1]], 2 * DIGEST_OVERHEAD + 29),
            (2, vec![ordered[2], ordered[4]], 2 * DIGEST_OVERHEAD + 29),
            (5, vec![ordered[5]], DIGEST_OVERHEAD + 29),
            (6, vec![ordered[6]], DIGEST_OVERHEAD + 25),
        ] {
            assert_eq!(
                limits
                    .prepare_group(ordered[start..].iter().copied(), &mut group, &mut || {
                        skipped += 1;
                        Ok(())
                    })
                    .unwrap(),
                bytes,
            );
            assert_eq!(group, expected);
        }
        assert!(!limits.batches(ordered[3]));
        assert_eq!(skipped, 1);
    }

    #[test]
    fn custom_batch_limit_and_instance_name_cannot_bypass_hard_caps() {
        let mut group = Vec::new();
        let small = sized_digests([1; MAX_BATCH_DIGESTS + 1]);
        let caps = BatchLimits::new(usize::MAX, 0);
        let mut check = || Ok(());
        caps.prepare_group(small.iter(), &mut group, &mut check)
            .unwrap();
        assert_eq!(group.len(), MAX_BATCH_DIGESTS);
        caps.prepare_group(small.iter().skip(MAX_BATCH_DIGESTS), &mut group, &mut check)
            .unwrap();
        assert_eq!(group.len(), 1);

        let exact = (MAX_WIRE_BYTES - DIGEST_OVERHEAD) as u64;
        let mixed = sized_digests([exact, exact + 1]);
        assert_eq!(
            caps.prepare_group(mixed.iter(), &mut group, &mut check)
                .unwrap(),
            MAX_WIRE_BYTES
        );
        assert_eq!(group.len(), 1);
        assert_eq!(group[0].size_bytes(), exact);
        assert!(!caps.batches(mixed.last().unwrap()));

        let one = MAX_WIRE_BYTES - INSTANCE_OVERHEAD - DIGEST_OVERHEAD;
        BatchLimits::new(usize::MAX, one - DIGEST_OVERHEAD)
            .prepare_group(small.iter(), &mut group, &mut check)
            .unwrap();
        assert_eq!(group.len(), 2);
        BatchLimits::new(usize::MAX, one + 1)
            .prepare_group(small.iter(), &mut group, &mut check)
            .unwrap();
        assert!(group.is_empty());
        assert!(!BatchLimits::new(usize::MAX, one + 1).batches(small.first().unwrap()));
    }

    type BatchResponse = proto::batch_read_blobs_response::Response;

    fn response(data: &[u8]) -> (ReapiDigest, BatchResponse) {
        let digest = ReapiDigest::of_bytes(data);
        let response = BatchResponse {
            digest: Some(to_proto(&digest)),
            data: data.to_vec(),
            status: Some(proto::google::rpc::Status::default()),
            ..Default::default()
        };
        (digest, response)
    }

    #[test]
    fn multi_read_requires_exact_complete_uncompressed_and_verified_membership() {
        let mut payloads = [response(b""), response(b"one"), response(b"second")];
        payloads.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        let requested = payloads.each_ref().map(|(digest, _)| digest);
        let [first, second, third] = payloads.each_ref().map(|(_, response)| response.clone());
        let check = |responses| {
            verify_batch_response(
                &requested,
                &proto::BatchReadBlobsResponse { responses },
                &mut || Ok(()),
                #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
                None,
            )?
            .map_or(Ok(()), |(_, failure)| Err(failure))
        };
        check(vec![third.clone(), second.clone(), first.clone()]).unwrap();
        assert!(check(vec![first.clone(), second.clone()]).is_err());
        assert!(check(vec![first.clone(), second.clone(), second.clone()]).is_err());
        assert!(
            check(vec![
                first.clone(),
                second.clone(),
                response(b"wrong digest").1
            ])
            .is_err()
        );
        let mut wrong_size = third.clone();
        wrong_size.digest.as_mut().unwrap().size_bytes += 1;
        assert!(check(vec![first.clone(), second.clone(), wrong_size]).is_err());
        let mut compressed = first.clone();
        compressed.compressor = 1;
        assert!(check(vec![third.clone(), second.clone(), compressed]).is_err());
        let mut statusless = first.clone();
        statusless.status = None;
        assert!(check(vec![third.clone(), second.clone(), statusless]).is_err());
        let mut oversized = first.clone();
        oversized.data.push(b'x');
        assert!(check(vec![third.clone(), second.clone(), oversized]).is_err());
        let mut corrupt = second.clone();
        assert!(!corrupt.data.is_empty());
        corrupt.data[0] ^= 1;
        assert!(
            check(vec![third.clone(), corrupt.clone(), first.clone()])
                .unwrap_err()
                .to_string()
                .starts_with("download digest mismatch:")
        );
        let mut missing = first;
        let status = missing.status.as_mut().unwrap();
        status.code = tonic::Code::NotFound as i32;
        status.message = "evicted between presence and verification".to_owned();
        assert_eq!(
            check(vec![third, corrupt, missing])
                .unwrap_err()
                .to_string(),
            "CAS status 5: evicted between presence and verification",
        );
    }

    #[test]
    fn sorted_batch_verification_observes_source_refusal_between_rows() {
        let mut rows = [response(b"one"), response(b"two")];
        rows.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        let requested = rows.each_ref().map(|(digest, _)| digest);
        let [first, mut second] = rows.each_ref().map(|(_, row)| row.clone());
        second.data[0] ^= 1;
        let batch = proto::BatchReadBlobsResponse {
            responses: vec![second, first],
        };
        let mut checked = 0;
        let error = verify_batch_response(
            &requested,
            &batch,
            &mut || {
                checked += 1;
                if checked == 2 {
                    return Err(io::Error::other("original scope refused"));
                }
                Ok(())
            },
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            None,
        )
        .unwrap_err();
        assert_eq!(checked, 2);
        assert!(
            matches!(error, CacheError::Source(message) if message == "original scope refused")
        );
    }

    #[tokio::test]
    async fn mixed_readback_reports_sorted_failures_after_one_unary() {
        let (first, first_response) = response(b"second");
        let (last, last_response) = response(b"one");
        let stream_body = [b'x'; 2048];
        let stream = ReapiDigest::of_bytes(&stream_body);
        assert!(first < stream && stream < last);
        let required = BTreeSet::from([first.clone(), stream.clone(), last.clone()]);
        let limits = || BatchLimits::new(1024, 0);

        for (early_missing, corrupt_stream, expected_error) in [
            (false, true, "download digest mismatch:"),
            (false, false, "CAS status 5: evicted"),
            (true, true, "CAS status 5: evicted"),
        ] {
            let mut first_response = first_response.clone();
            let mut last_response = last_response.clone();
            let missing = if early_missing {
                &mut first_response
            } else {
                &mut last_response
            };
            let status = missing.status.as_mut().unwrap();
            status.code = tonic::Code::NotFound as i32;
            status.message = "evicted".to_owned();
            let mut supplied_stream = stream_body;
            if corrupt_stream {
                supplied_stream[0] ^= 1;
            }
            let calls = Mutex::new(Vec::new());
            let error = verify_required_in_order(
                &required,
                limits(),
                || Ok(()),
                |group, budget| {
                    assert_eq!(group, [&first, &last]);
                    assert_eq!(budget, 2 * DIGEST_OVERHEAD + b"secondone".len());
                    calls.lock().unwrap().push("batch");
                    ready(Ok(proto::BatchReadBlobsResponse {
                        responses: vec![last_response.clone(), first_response.clone()],
                    }))
                },
                |digest| {
                    assert_eq!(digest, &stream);
                    calls.lock().unwrap().push("stream");
                    let mut size = 0;
                    let mut hasher = Sha256::new();
                    ready(
                        consume_chunk(
                            &supplied_stream,
                            digest,
                            &mut size,
                            &mut hasher,
                            &mut |_| Ok(()),
                        )
                        .and_then(|()| verify_download(digest, size, hasher)),
                    )
                },
                #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
                None,
            )
            .await
            .unwrap_err();
            assert!(error.to_string().starts_with(expected_error), "{error}");
            let expected_calls: &[_] = if early_missing {
                &["batch"]
            } else {
                &["batch", "stream"]
            };
            assert_eq!(calls.into_inner().unwrap().as_slice(), expected_calls);
        }
    }

    #[tokio::test]
    async fn source_refusal_stops_lookahead_through_a_stream_only_tail() {
        let required = sized_digests([1, 2048, 2048, 2048]);
        let mut checks = 0;
        let error = verify_required_in_order(
            &required,
            BatchLimits::new(1024, 0),
            || {
                checks += 1;
                if checks == 3 {
                    Err(io::Error::other("scope cancelled while scanning"))
                } else {
                    Ok(())
                }
            },
            |_, _| -> std::future::Ready<Result<proto::BatchReadBlobsResponse, CacheError>> {
                panic!("cancelled scan cannot dispatch a batch")
            },
            |_| -> std::future::Ready<Result<(), CacheError>> {
                panic!("cancelled scan cannot dispatch a stream")
            },
            #[cfg(all(feature = "cas-readback-probe", target_os = "linux"))]
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(checks, 3);
        assert!(
            matches!(error, CacheError::Source(message) if message == "scope cancelled while scanning")
        );
    }
}
