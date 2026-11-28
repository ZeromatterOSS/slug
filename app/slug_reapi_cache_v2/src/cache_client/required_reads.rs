//! Bounded, ordered CAS verification for one action's complete input closure.
use std::collections::BTreeSet;
use std::io;
use std::iter::Peekable;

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
#[cfg(feature = "cas-readback-probe")]
use super::readback_probe::ReadTiming;
#[cfg(feature = "cas-readback-probe")]
use super::readback_probe::ReadbackPlan;
#[cfg(feature = "cas-readback-probe")]
use super::readback_probe::ReadbackProbe;
#[cfg(feature = "cas-readback-probe")]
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

    fn take_group<'a>(
        &self,
        remaining: &mut Peekable<impl Iterator<Item = &'a ReapiDigest>>,
        group: &mut Vec<&'a ReapiDigest>,
    ) -> usize {
        group.clear();
        let mut bytes_left = self.response_bytes;
        while group.len() < self.count {
            let Some(digest) = remaining.peek() else {
                break;
            };
            let Some(left) =
                bytes_left.checked_sub(digest.size_bytes().saturating_add(DIGEST_OVERHEAD as u64))
            else {
                break;
            };
            group.push(remaining.next().expect("peeked required digest"));
            bytes_left = left;
        }
        (self.response_bytes - bytes_left) as usize
    }
}

impl CacheClient {
    #[cfg(feature = "cas-readback-probe")]
    pub fn readback_probe_plan(&self, required: &BTreeSet<ReapiDigest>) -> ReadbackPlan {
        let limits = BatchLimits::new(self.policy.max_batch_bytes, self.instance_name.len());
        let mut remaining = required.iter().peekable();
        let mut group = Vec::with_capacity(limits.count.min(required.len()));
        let mut required_counts = [[0; 2]; 2];
        let mut planned_rpcs = [0; 2];
        let mut fingerprint = Sha256::new();
        fingerprint.update(b"slug-wp425-cas-readback-plan-v1");
        let mut shape = Sha256::new();
        shape.update(b"slug-wp425-cas-group-shape-v1");
        while remaining.peek().is_some() {
            let response_limit = limits.take_group(&mut remaining, &mut group);
            let route = usize::from(group.is_empty());
            if route == 1 {
                group.push(remaining.next().expect("peeked required digest"));
            }
            planned_rpcs[route] += 1;
            required_counts[route][0] += group.len() as u128;
            shape.update([route as u8]);
            shape.update((group.len() as u64).to_be_bytes());
            shape.update((response_limit as u64).to_be_bytes());
            for digest in &group {
                required_counts[route][1] += u128::from(digest.size_bytes());
                digest_row(&mut fingerprint, route, digest);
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

    /// Verify every required digest in sorted order without retaining its bytes.
    /// A streamed digest is a barrier between contiguous unary groups.
    pub async fn verify_required_blobs(
        &self,
        required: &BTreeSet<ReapiDigest>,
        check_active: impl FnMut() -> io::Result<()> + Send,
    ) -> Result<(), CacheError> {
        self.verify_required_blobs_inner(
            required,
            check_active,
            #[cfg(feature = "cas-readback-probe")]
            None,
        )
        .await
    }

    #[cfg(feature = "cas-readback-probe")]
    pub async fn verify_required_blobs_profiled(
        &self,
        required: &BTreeSet<ReapiDigest>,
        check_active: impl FnMut() -> io::Result<()> + Send,
        probe: &mut ReadbackProbe,
    ) -> Result<(), CacheError> {
        self.verify_required_blobs_inner(required, check_active, Some(probe))
            .await
    }

    async fn verify_required_blobs_inner(
        &self,
        required: &BTreeSet<ReapiDigest>,
        mut check_active: impl FnMut() -> io::Result<()> + Send,
        #[cfg(feature = "cas-readback-probe")] mut probe: Option<&mut ReadbackProbe>,
    ) -> Result<(), CacheError> {
        let limits = BatchLimits::new(self.policy.max_batch_bytes, self.instance_name.len());
        let mut remaining = required.iter().peekable();
        let mut group = Vec::with_capacity(limits.count.min(required.len()));
        while remaining.peek().is_some() {
            let response_limit = limits.take_group(&mut remaining, &mut group);
            active(&mut check_active)?;
            if group.is_empty() {
                let digest = remaining.next().expect("peeked required digest");
                // Reuse the exact ByteStream path, including when the blob
                // could fit the ordinary uncapped singleton BatchRead.
                self.read_blob_verified_on_route(
                    digest,
                    false,
                    |_| Ok(()),
                    #[cfg(feature = "cas-readback-probe")]
                    probe.as_deref_mut().map(|p| p.begin(1, &[digest])),
                )
                .await?;
            } else {
                self.verify_batch(
                    &group,
                    response_limit,
                    &mut check_active,
                    #[cfg(feature = "cas-readback-probe")]
                    probe.as_deref_mut().map(|p| p.begin(0, &group)),
                )
                .await?;
            }
            #[cfg(feature = "cas-readback-probe")]
            if let Some(probe) = probe.as_deref_mut() {
                probe.finish();
            }
        }
        Ok(())
    }

    async fn verify_batch(
        &self,
        group: &[&ReapiDigest],
        response_limit: usize,
        check_active: &mut (impl FnMut() -> io::Result<()> + Send),
        #[cfg(feature = "cas-readback-probe")] mut probe: Option<&mut ReadTiming>,
    ) -> Result<(), CacheError> {
        let request = proto::BatchReadBlobsRequest {
            instance_name: self.instance_name.clone(),
            digests: group.iter().map(|digest| to_proto(digest)).collect(),
            ..Default::default()
        };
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
        let response = measure_readback!(probe, Batch, cas.batch_read_blobs(request).await)
            .map_err(CacheError::Transport)?
            .into_inner();
        #[cfg(feature = "cas-readback-probe")]
        if let Some(probe) = probe.as_deref_mut() {
            probe.rpc_ended = true;
        }
        active(check_active)?;
        verify_batch_response(
            group,
            &response,
            check_active,
            #[cfg(feature = "cas-readback-probe")]
            probe,
        )
    }
}

fn active(check_active: &mut impl FnMut() -> io::Result<()>) -> Result<(), CacheError> {
    check_active().map_err(|error| CacheError::Source(error.to_string()))
}

fn verify_batch_response(
    requested: &[&ReapiDigest],
    batch: &proto::BatchReadBlobsResponse,
    check_active: &mut impl FnMut() -> io::Result<()>,
    #[cfg(feature = "cas-readback-probe")] mut probe: Option<&mut ReadTiming>,
) -> Result<(), CacheError> {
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
    for (digest, response) in requested.iter().zip(ordered) {
        active(check_active)?;
        let bytes = read_response_data(response.ok_or_else(incomplete)?)?;
        let mut size = 0;
        let mut hasher = Sha256::new();
        measure_readback!(
            probe,
            SizeAndSha,
            consume_chunk(bytes, digest, &mut size, &mut hasher, &mut |_| Ok(()))
        )?;
        #[cfg(feature = "cas-readback-probe")]
        if let Some(probe) = probe.as_deref_mut() {
            probe.consumed(bytes.len());
        }
        measure_readback!(probe, SizeAndSha, verify_download(digest, size, hasher))?;
        #[cfg(feature = "cas-readback-probe")]
        if let Some(probe) = probe.as_deref_mut() {
            probe.verified(digest);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sized_digests(sizes: impl IntoIterator<Item = u64>) -> BTreeSet<ReapiDigest> {
        sizes
            .into_iter()
            .enumerate()
            .map(|(index, size)| ReapiDigest::new(format!("{index:064x}"), size).unwrap())
            .collect()
    }

    #[test]
    fn contiguous_groups_keep_stream_barriers_and_respect_advertised_bytes() {
        let inputs = sized_digests([19, 10, 20, 2048, 21, 29, 25]);
        let ordered = inputs.iter().collect::<Vec<_>>();
        let mut remaining = inputs.iter().peekable();
        let mut group = Vec::new();
        // Two envelopes and 29 payload bytes fit exactly. The next
        // small digest starts a group, and a stream then breaks that run.
        let limits = BatchLimits::new(2 * DIGEST_OVERHEAD + 29, 0);
        assert_eq!(
            limits.take_group(&mut remaining, &mut group),
            2 * DIGEST_OVERHEAD + 29
        );
        assert_eq!(group, ordered[..2]);
        assert_eq!(
            limits.take_group(&mut remaining, &mut group),
            DIGEST_OVERHEAD + 20
        );
        assert_eq!(group, ordered[2..3]);
        limits.take_group(&mut remaining, &mut group);
        assert!(group.is_empty());
        assert_eq!(remaining.next(), Some(ordered[3]));
        limits.take_group(&mut remaining, &mut group);
        assert_eq!(group, ordered[4..5]);
        limits.take_group(&mut remaining, &mut group);
        assert_eq!(group, ordered[5..6]);
        limits.take_group(&mut remaining, &mut group);
        assert_eq!(group, ordered[6..]);
        assert_eq!(remaining.next(), None);
    }

    #[test]
    fn custom_batch_limit_and_instance_name_cannot_bypass_hard_caps() {
        let mut group = Vec::new();
        let small = sized_digests([1; MAX_BATCH_DIGESTS + 1]);
        let caps = BatchLimits::new(usize::MAX, 0);
        let mut remaining = small.iter().peekable();
        caps.take_group(&mut remaining, &mut group);
        assert_eq!(group.len(), MAX_BATCH_DIGESTS);
        caps.take_group(&mut remaining, &mut group);
        assert_eq!(group.len(), 1);

        let exact = (MAX_WIRE_BYTES - DIGEST_OVERHEAD) as u64;
        let mixed = sized_digests([exact, exact + 1]);
        let mut remaining = mixed.iter().peekable();
        assert_eq!(caps.take_group(&mut remaining, &mut group), MAX_WIRE_BYTES);
        assert_eq!(group.len(), 1);
        assert_eq!(group[0].size_bytes(), exact);
        caps.take_group(&mut remaining, &mut group);
        assert!(group.is_empty());
        assert_eq!(remaining.next().unwrap().size_bytes(), exact + 1);

        let one = MAX_WIRE_BYTES - INSTANCE_OVERHEAD - DIGEST_OVERHEAD;
        let mut remaining = small.iter().peekable();
        BatchLimits::new(usize::MAX, one - DIGEST_OVERHEAD).take_group(&mut remaining, &mut group);
        assert_eq!(group.len(), 2);
        BatchLimits::new(usize::MAX, one + 1).take_group(&mut remaining, &mut group);
        assert!(group.is_empty());
        assert!(remaining.peek().is_some());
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
                #[cfg(feature = "cas-readback-probe")]
                None,
            )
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
            #[cfg(feature = "cas-readback-probe")]
            None,
        )
        .unwrap_err();
        assert_eq!(checked, 2);
        assert!(
            matches!(error, CacheError::Source(message) if message == "original scope refused")
        );
    }
}
