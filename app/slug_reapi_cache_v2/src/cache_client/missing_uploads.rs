//! Bounded uploads of already selected in-memory CAS blobs.
use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use prost::Message;

use super::CacheClient;
use super::CacheError;
use super::DIGEST_OVERHEAD;
use super::INSTANCE_OVERHEAD;
use super::MAX_BATCH_DIGESTS;
use super::MAX_WIRE_BYTES;
use super::ReapiBlob;
use super::check_status;
use super::from_proto;
use super::proto;
use super::to_proto;

impl CacheClient {
    pub async fn upload_missing(&self, blobs: &[ReapiBlob]) -> Result<(), CacheError> {
        self.upload_missing_checked(blobs, || Ok(())).await
    }

    /// Upload selected blobs in input order, batching consecutive small blobs.
    /// The caller owns missing-blob selection and active source custody.
    pub async fn upload_missing_checked(
        &self,
        blobs: &[impl Borrow<ReapiBlob> + Sync],
        mut check_active: impl FnMut() -> Result<(), CacheError> + Send,
    ) -> Result<(), CacheError> {
        let wire_budget = MAX_WIRE_BYTES
            .saturating_sub(self.instance_name.len().saturating_add(INSTANCE_OVERHEAD));
        let batch_budget = wire_budget.min(self.policy.max_batch_bytes);
        let mut available = batch_budget;
        let mut first = 0;
        let mut seen = BTreeSet::new();
        for (index, blob) in blobs.iter().enumerate() {
            check_active()?;
            let blob = blob.borrow();
            let invalid = if !seen.insert(blob.digest()) {
                Some("duplicate CAS upload digest")
            } else if blob.digest().verify_bytes(blob.data()).is_err() {
                Some("CAS upload bytes do not match digest")
            } else {
                None
            };
            if let Some(error) = invalid {
                // Preserve a prior group's failure precedence over this item.
                self.batch_upload(&blobs[first..index], &mut check_active)
                    .await?;
                return Err(CacheError::Protocol(error.to_owned()));
            }

            let envelope = blob.data().len().saturating_add(DIGEST_OVERHEAD);
            if index - first == MAX_BATCH_DIGESTS || envelope > available {
                self.batch_upload(&blobs[first..index], &mut check_active)
                    .await?;
                first = index;
                available = batch_budget;
            }
            if envelope > available {
                check_active()?;
                self.stream_upload(blob).await?;
                first = index + 1;
            } else {
                available -= envelope;
            }
        }
        self.batch_upload(&blobs[first..], &mut check_active)
            .await?;
        check_active()
    }

    async fn batch_upload(
        &self,
        blobs: &[impl Borrow<ReapiBlob> + Sync],
        check_active: &mut (impl FnMut() -> Result<(), CacheError> + Send),
    ) -> Result<(), CacheError> {
        if blobs.is_empty() {
            return Ok(());
        }
        let request = proto::BatchUpdateBlobsRequest {
            instance_name: self.instance_name.clone(),
            requests: blobs
                .iter()
                .map(Borrow::borrow)
                .map(|blob| proto::batch_update_blobs_request::Request {
                    digest: Some(to_proto(blob.digest())),
                    data: blob.data().to_vec(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        if request.encoded_len() > MAX_WIRE_BYTES {
            return Err(CacheError::Protocol(
                "BatchUpdateBlobs request exceeds its wire limit".to_owned(),
            ));
        }
        check_active()?;
        let mut cas =
            proto::content_addressable_storage_client::ContentAddressableStorageClient::new(
                self.channel.clone(),
            )
            .max_encoding_message_size(MAX_WIRE_BYTES)
            .max_decoding_message_size(MAX_WIRE_BYTES);
        let response = cas
            .batch_update_blobs(request)
            .await
            .map_err(CacheError::Transport)?
            .into_inner();
        validate_upload_response(blobs, &response)
    }
}

fn validate_upload_response(
    blobs: &[impl Borrow<ReapiBlob>],
    batch: &proto::BatchUpdateBlobsResponse,
) -> Result<(), CacheError> {
    if batch.responses.len() != blobs.len() {
        return Err(CacheError::Protocol(
            "BatchUpdateBlobs omitted or duplicated response".to_owned(),
        ));
    }
    let mut statuses = BTreeMap::new();
    for response in &batch.responses {
        let digest = response
            .digest
            .as_ref()
            .ok_or_else(|| CacheError::Protocol("BatchUpdateBlobs omitted a digest".to_owned()))?;
        if statuses
            .insert(from_proto(digest)?, response.status.as_ref())
            .is_some()
        {
            return Err(CacheError::Protocol(
                "BatchUpdateBlobs duplicated a digest".to_owned(),
            ));
        }
    }
    // Validate correspondence before accepting any status, then report the
    // first failure in request order regardless of the server's response order.
    if blobs
        .iter()
        .any(|blob| !statuses.contains_key(blob.borrow().digest()))
    {
        return Err(CacheError::Protocol(
            "BatchUpdateBlobs returned a different digest".to_owned(),
        ));
    }
    for blob in blobs {
        check_status(statuses[blob.borrow().digest()])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
