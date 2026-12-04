//! Bounded, ordered CAS verification for one action's complete input closure.
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::sync::OnceLock;

use futures::FutureExt;
use futures::StreamExt;
use futures::future::Either;
use futures::future::select;
use futures::stream::FuturesUnordered;
use prost::Message;
use sha2::Digest as _;
use sha2::Sha256;

use super::CacheClient;
use super::CacheError;
use super::DIGEST_OVERHEAD;
use super::INSTANCE_OVERHEAD;
use super::MAX_BATCH_DIGESTS;
use super::MAX_WIRE_BYTES;
use super::ReapiDigest;
use super::consume_chunk;
use super::from_proto;
use super::proto;
use super::read_response_data;
use super::to_proto;
use super::verify_download;

mod stream_worker;
use stream_worker::StreamWorker;
use stream_worker::WORKER_BYTES;

// Resource separator, blobs prefix, digest, size, and protobuf/gRPC framing.
const STREAM_REQUEST_OVERHEAD: usize = 128;
const STREAM_READERS: usize = 2;
const STREAM_WINDOW: usize = 8;

struct BatchLimits {
    response_bytes: u64,
    count: usize,
    pair_streams: bool,
    pair_batches: bool,
}

struct BatchPlan<'a> {
    response_limit: usize,
    following: Option<&'a ReapiDigest>,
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
            // Both requests together fit the local wire budget. Keep larger
            // names on the existing single-stream path.
            pair_streams: instance_name_bytes.saturating_add(STREAM_REQUEST_OVERHEAD)
                <= MAX_WIRE_BYTES / 2,
            // Reserve half for each complete unary request, including both
            // copies of the instance name and each group's digest envelopes.
            pair_batches: instance_name_bytes
                .saturating_add(INSTANCE_OVERHEAD + MAX_BATCH_DIGESTS * DIGEST_OVERHEAD)
                <= MAX_WIRE_BYTES / 2,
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
    ) -> Result<BatchPlan<'a>, CacheError> {
        group.clear();
        let mut bytes_left = self.response_bytes;
        let mut following = None;
        for digest in remaining {
            if group.len() == self.count {
                following = self.batches(digest).then_some(digest);
                break;
            }
            let bytes = digest_budget(digest);
            if bytes > self.response_bytes {
                active(check_active)?;
                continue;
            }
            let Some(left) = bytes_left.checked_sub(bytes) else {
                following = Some(digest);
                break;
            };
            group.push(digest);
            bytes_left = left;
        }
        Ok(BatchPlan {
            response_limit: (self.response_bytes - bytes_left) as usize,
            following,
        })
    }

    fn next_stream<'a>(
        &self,
        remaining: impl Iterator<Item = &'a ReapiDigest>,
        last_batched: Option<&ReapiDigest>,
        failed_small: Option<&ReapiDigest>,
        check_active: &mut impl FnMut() -> io::Result<()>,
    ) -> Result<Option<&'a ReapiDigest>, CacheError> {
        if !self.pair_streams {
            return Ok(None);
        }
        for digest in remaining {
            if !self.batches(digest) {
                active(check_active)?;
                return Ok(Some(digest));
            }
            if last_batched.is_none_or(|last| digest > last)
                || failed_small.is_some_and(|failed| digest >= failed)
            {
                break;
            }
            active(check_active)?;
        }
        Ok(None)
    }
}

fn digest_budget(digest: &ReapiDigest) -> u64 {
    digest.size_bytes().saturating_add(DIGEST_OVERHEAD as u64)
}

impl CacheClient {
    /// Verify this action's complete required closure. Small blobs can be read
    /// ahead of streams, with per-digest failures reported in sorted order.
    pub async fn verify_required_blobs(
        &self,
        required: &BTreeSet<ReapiDigest>,
        check_active: impl FnMut() -> io::Result<()> + Send,
    ) -> Result<(), CacheError> {
        let limits = BatchLimits::new(self.policy.max_batch_bytes, self.instance_name.len());
        self.verify_required_with_streams(required, limits, check_active, |digest, _| {
            self.read_blob_verified_on_route(digest, false, || Ok(()), |_| Ok(()))
        })
        .await
    }

    /// Same verification with one optional, prepaid worker for a paired stream.
    /// The activity check must be thread-safe and independent of the IO driver.
    /// The worker joins before the caller's reservation is released.
    pub async fn verify_required_blobs_with_worker<Credit: Send + Sync>(
        self: &Arc<Self>,
        required: &BTreeSet<ReapiDigest>,
        check_active: impl Fn() -> io::Result<()> + Clone + Send + Sync + 'static,
        reserve_worker: impl FnOnce(usize) -> Option<Credit> + Send,
    ) -> Result<(), CacheError> {
        let limits = BatchLimits::new(self.policy.max_batch_bytes, self.instance_name.len());
        // Admission happens at the first legal paired dispatch. The tuple
        // joins the worker before refunding its credit on every exit.
        let worker_slot = &OnceLock::new();
        let mut reserve_worker = Some(reserve_worker);
        let check_stream = &check_active;
        self.verify_required_with_streams(
            required,
            limits,
            || check_active(),
            |digest, paired| {
                let worker = if paired {
                    worker_slot
                        .get_or_init(|| {
                            let reserve = reserve_worker.take()?;
                            let credit = reserve(WORKER_BYTES)?;
                            StreamWorker::start(self.clone(), check_active.clone())
                                .map(|worker| (worker, credit))
                        })
                        .as_ref()
                        .map(|(worker, _)| worker)
                } else {
                    None
                };
                async move {
                    let check = || active(&mut || check_stream());
                    if let Some(worker) = worker {
                        worker.read_or_inline(self, digest, check).await
                    } else {
                        self.read_blob_verified_on_route(digest, false, check, |_| Ok(()))
                            .await
                    }
                }
            },
        )
        .await
    }

    async fn verify_required_with_streams<'a, Stream>(
        &self,
        required: &'a BTreeSet<ReapiDigest>,
        limits: BatchLimits,
        check_active: impl FnMut() -> io::Result<()> + Send,
        read_stream: impl FnMut(&'a ReapiDigest, bool) -> Stream + Send,
    ) -> Result<(), CacheError>
    where
        Stream: Future<Output = Result<(), CacheError>> + Send,
    {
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
            read_stream,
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
    mut read_stream: impl FnMut(&'a ReapiDigest, bool) -> Stream + Send,
) -> Result<(), CacheError>
where
    Batch: Future<Output = Result<proto::BatchReadBlobsResponse, CacheError>> + Send,
    Stream: Future<Output = Result<(), CacheError>> + Send,
{
    let mut remaining = required.iter();
    let mut group = Vec::with_capacity(limits.count.min(required.len()));
    let mut next_group = Vec::new();
    let mut last_batched = None;
    let mut deferred = None;
    let mut prefetched: Option<CheckedBatch<'a>> = None;
    while let Some(digest) = remaining.next() {
        active(&mut check_active)?;
        if !limits.batches(digest) {
            let mut planned = remaining.clone();
            let mut lookahead = |check_active: &mut _| {
                limits.next_stream(
                    &mut planned,
                    last_batched,
                    deferred.as_ref().map(|(failed, _)| *failed),
                    check_active,
                )
            };
            let second = lookahead(&mut check_active)?;
            if let Some(second) = second {
                verify_stream_window(
                    [digest, second],
                    &mut remaining,
                    lookahead,
                    &mut check_active,
                    &mut read_stream,
                )
                .await?;
            } else {
                read_stream(digest, false).await?;
            }
            continue;
        }
        if last_batched.is_none_or(|last| digest > last) {
            if let Some(batch) = prefetched.take() {
                debug_assert_eq!(digest, batch.first);
                active(&mut check_active)?;
                deferred = batch.result?;
                last_batched = Some(batch.last);
            } else {
                let plan = limits.prepare_group(
                    std::iter::once(digest).chain(remaining.clone()),
                    &mut group,
                    &mut check_active,
                )?;
                active(&mut check_active)?;
                last_batched = group.last().copied();
                if let Some(first) = plan.following.filter(|_| limits.pair_batches) {
                    let next = limits.prepare_group(
                        required.range(first..),
                        &mut next_group,
                        &mut check_active,
                    )?;
                    active(&mut check_active)?;
                    let (failure, reply) = read_batch_pair(
                        read_batch(&group, plan.response_limit),
                        read_batch(&next_group, next.response_limit),
                        |reply| check_batch_reply(&group, reply, &mut check_active),
                    )
                    .await?;
                    deferred = failure;
                    if let Some(reply) = reply {
                        // A newer transport or digest failure waits at its
                        // sorted position. A Source refusal stops the scope.
                        let result = check_batch_reply(&next_group, reply, &mut check_active);
                        let result = match result {
                            Err(error @ CacheError::Source(_)) => return Err(error),
                            other => other,
                        };
                        prefetched = Some(CheckedBatch {
                            first,
                            last: *next_group.last().expect("following group is nonempty"),
                            result,
                        });
                    }
                    next_group.clear();
                } else {
                    let reply = read_batch(&group, plan.response_limit).await;
                    deferred = check_batch_reply(&group, reply, &mut check_active)?;
                }
            }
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

async fn verify_stream_window<'a, Active, Read>(
    initial: [&'a ReapiDigest; STREAM_READERS],
    remaining: &mut impl Iterator<Item = &'a ReapiDigest>,
    mut lookahead: impl FnMut(&mut Active) -> Result<Option<&'a ReapiDigest>, CacheError>,
    check_active: &mut Active,
    read_stream: &mut impl FnMut(&'a ReapiDigest, bool) -> Read,
) -> Result<(), CacheError>
where
    Active: FnMut() -> io::Result<()>,
    Read: Future<Output = Result<(), CacheError>>,
{
    enum ReadState {
        Pending,
        Reading,
        Verified,
        Failed,
    }

    // Each admitted position holds a borrowed digest and a status. Only the
    // first failure in digest order can be reported, so retain its error once.
    // The oldest pending digest and largest eligible digest share two readers.
    const { assert!(STREAM_WINDOW * std::mem::size_of::<(&ReapiDigest, ReadState)>() <= 128) };
    let mut checked = initial[0];
    let mut initial = initial.into_iter();
    let mut check_position = |digest, check_active: &mut Active| -> Result<(), CacheError> {
        while checked != digest {
            checked = remaining.next().expect("stream is in the same cursor");
            active(check_active)?;
        }
        Ok(())
    };
    let mut in_flight = FuturesUnordered::new();
    let mut ordered = VecDeque::<(_, ReadState)>::with_capacity(STREAM_WINDOW);
    let mut accepted = 0;
    let mut end_of_window = false;
    let mut first_failure: Option<(usize, CacheError)> = None;
    loop {
        while let Some((digest, state)) = ordered.front() {
            check_position(*digest, check_active)?;
            match state {
                ReadState::Pending | ReadState::Reading => break,
                ReadState::Verified => {
                    ordered.pop_front();
                    accepted += 1;
                }
                ReadState::Failed => {
                    let (position, error) = first_failure.take().expect("missing stream failure");
                    debug_assert_eq!(position, accepted);
                    return Err(error);
                }
            }
        }
        while !end_of_window && ordered.len() < STREAM_WINDOW {
            let next = match initial.next() {
                Some(digest) => Some(digest),
                None => lookahead(check_active)?,
            };
            let Some(digest) = next else {
                end_of_window = true;
                break;
            };
            ordered.push_back((digest, ReadState::Pending));
        }
        while in_flight.len() < STREAM_READERS {
            let head_waiting = matches!(ordered.front(), Some((_, ReadState::Pending)));
            let eligible = first_failure
                .as_ref()
                .map_or(ordered.len(), |(position, _)| position - accepted);
            let mut pending = ordered
                .iter_mut()
                .take(eligible)
                .enumerate()
                .filter(|(_, (_, state))| matches!(state, ReadState::Pending));
            let next = if head_waiting || in_flight.is_empty() {
                pending.next()
            } else {
                pending
                    .rev()
                    .max_by_key(|(_, (digest, _))| digest.size_bytes())
            };
            let Some((slot, (digest, state))) = next else {
                break;
            };
            active(check_active)?;
            *state = ReadState::Reading;
            let index = accepted + slot;
            in_flight.push(
                read_stream(*digest, !in_flight.is_empty()).map(move |result| (index, result)),
            );
        }
        let Some((index, result)) = in_flight.next().await else {
            debug_assert!(ordered.is_empty());
            return Ok(());
        };
        ordered[index - accepted].1 = match result {
            Ok(()) => ReadState::Verified,
            Err(error) => {
                end_of_window = true;
                if first_failure
                    .as_ref()
                    .is_none_or(|(prior, _)| index < *prior)
                {
                    first_failure = Some((index, error));
                }
                ReadState::Failed
            }
        };
    }
}

fn active(check_active: &mut impl FnMut() -> io::Result<()>) -> Result<(), CacheError> {
    check_active().map_err(|error| CacheError::Source(error.to_string()))
}

type DigestFailure<'a> = (&'a ReapiDigest, CacheError);
type BatchReply = Result<proto::BatchReadBlobsResponse, CacheError>;

// Only the next group's verified coverage and deferred failure survive
// until its first digest. Reply bytes and both futures retire before streams.
struct CheckedBatch<'a> {
    first: &'a ReapiDigest,
    last: &'a ReapiDigest,
    result: Result<Option<DigestFailure<'a>>, CacheError>,
}

async fn read_batch_pair<'a>(
    first: impl Future<Output = BatchReply>,
    second: impl Future<Output = BatchReply>,
    check_first: impl FnOnce(BatchReply) -> Result<Option<DigestFailure<'a>>, CacheError>,
) -> Result<(Option<DigestFailure<'a>>, Option<BatchReply>), CacheError> {
    futures::pin_mut!(first, second);
    match select(first, second).await {
        Either::Left((reply, second)) => {
            let failure = check_first(reply)?;
            if failure.is_some() {
                return Ok((failure, None));
            }
            Ok((None, Some(second.await)))
        }
        Either::Right((reply, first)) => {
            let failure = check_first(first.await)?;
            let next = failure.is_none().then_some(reply);
            Ok((failure, next))
        }
    }
}

fn check_batch_reply<'a>(
    group: &[&'a ReapiDigest],
    reply: BatchReply,
    check_active: &mut impl FnMut() -> io::Result<()>,
) -> Result<Option<DigestFailure<'a>>, CacheError> {
    let reply = reply?;
    active(check_active)?;
    verify_batch_response(group, &reply, check_active)
}

fn verify_batch_response<'a>(
    requested: &[&'a ReapiDigest],
    batch: &proto::BatchReadBlobsResponse,
    check_active: &mut impl FnMut() -> io::Result<()>,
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
    }
    Ok(None)
}

fn verify_read_response(
    digest: &ReapiDigest,
    response: &proto::batch_read_blobs_response::Response,
) -> Result<(), CacheError> {
    let bytes = read_response_data(digest, response)?;
    let mut size = 0;
    let mut hasher = Sha256::new();
    consume_chunk(bytes, digest, &mut size, &mut hasher, &mut |_| Ok(()))?;
    verify_download(digest, size, hasher)
}

#[cfg(test)]
mod stream_pair_tests;

#[cfg(test)]
mod tests {
    use std::future::ready;
    use std::sync::Mutex;

    use super::*;

    pub(super) fn sized_digests(sizes: impl IntoIterator<Item = u64>) -> BTreeSet<ReapiDigest> {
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
                    .unwrap()
                    .response_limit,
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
                .unwrap()
                .response_limit,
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
        let error = verify_batch_response(&requested, &batch, &mut || {
            checked += 1;
            if checked == 2 {
                return Err(io::Error::other("original scope refused"));
            }
            Ok(())
        })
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
                |digest, _| {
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
            |_, _| -> std::future::Ready<Result<(), CacheError>> {
                panic!("cancelled scan cannot dispatch a stream")
            },
        )
        .await
        .unwrap_err();
        assert_eq!(checks, 3);
        assert!(
            matches!(error, CacheError::Source(message) if message == "scope cancelled while scanning")
        );
    }
}
