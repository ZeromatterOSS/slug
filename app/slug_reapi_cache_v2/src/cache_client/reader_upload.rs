//! Bounded input ownership and cancellation for verified ByteStream writes.

use std::future::Future;
use std::io::ErrorKind;

use futures::Stream;
use futures::stream;
use sha2::Digest as _;
use sha2::Sha256;
use sha2::digest::Output;
use tokio::io::AsyncRead;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tokio::sync::oneshot;

use super::CacheError;
use super::ReapiDigest;
use super::TransferPolicy;
use super::bytestream;

pub(super) async fn upload<R, F, Fut>(
    reader: R,
    expected: &ReapiDigest,
    resource: String,
    chunk_bytes: usize,
    write: F,
) -> Result<(), CacheError>
where
    R: AsyncRead + Unpin,
    F: FnOnce(UploadRequests) -> Fut,
    Fut: Future<Output = Result<bytestream::WriteResponse, CacheError>>,
{
    let (sender, receiver) = mpsc::channel(1);
    let (done, checksum) = oneshot::channel();
    let producer = produce(reader, expected, resource, chunk_bytes, sender, checksum);
    let rpc = write(UploadRequests {
        receiver,
        checksum: (expected.size_bytes() != 0).then(|| Checksum {
            hash: Sha256::new(),
            size: expected.size_bytes(),
            done,
        }),
    });
    tokio::pin!(producer, rpc);
    let response = tokio::select! {
        biased;
        produced = &mut producer => {
            produced?;
            rpc.await?
        }
        response = &mut rpc => {
            response?;
            return Err(CacheError::Protocol(
                "ByteStream responded before local upload verification completed".to_owned(),
            ));
        }
    };
    if response.committed_size != expected.size_bytes() as i64 {
        return Err(CacheError::Protocol(format!(
            "ByteStream committed {} of {} bytes",
            response.committed_size,
            expected.size_bytes(),
        )));
    }
    Ok(())
}

pub(super) struct UploadRequests {
    receiver: mpsc::Receiver<bytestream::WriteRequest>,
    checksum: Option<Checksum>,
}

struct Checksum {
    hash: Sha256,
    size: u64,
    done: oneshot::Sender<Output<Sha256>>,
}

impl UploadRequests {
    pub(super) fn into_stream(self) -> impl Stream<Item = bytestream::WriteRequest> + Send {
        stream::unfold(self, |mut requests| async {
            requests.next().await.map(|request| (request, requests))
        })
    }

    async fn next(&mut self) -> Option<bytestream::WriteRequest> {
        let request = self.receiver.recv().await?;
        if let Some(checksum) = &mut self.checksum {
            let last = request.write_offset as u64 + request.data.len() as u64 == checksum.size;
            // Give the producer a chance to start its next normally permitted
            // read on a current-thread runtime while this frame is hashed.
            if !last && request.data.len() >= TransferPolicy::default().chunk_bytes {
                tokio::task::yield_now().await;
            }
            checksum.hash.update(&request.data);
            if last {
                let checksum = self.checksum.take().unwrap();
                let _ = checksum.done.send(checksum.hash.finalize());
            }
        }
        Some(request)
    }
}

async fn produce<R: AsyncRead + Unpin>(
    mut reader: R,
    expected: &ReapiDigest,
    mut resource: String,
    chunk_bytes: usize,
    sender: mpsc::Sender<bytestream::WriteRequest>,
    mut checksum: oneshot::Receiver<Output<Sha256>>,
) -> Result<(), CacheError> {
    let mut size = 0u64;
    loop {
        // Backpressure applies before reading or allocating the next payload.
        let permit = sender.reserve().await.map_err(|_| stopped_consuming())?;
        let remaining = expected.size_bytes() - size;
        // Wait for the last payload's checksum before reading EOF. The final
        // source read still checks the current scope and detects growth.
        let hash = if remaining == 0 && size != 0 {
            Some((&mut checksum).await.map_err(|_| stopped_consuming())?)
        } else {
            None
        };
        let limit = (remaining + 1).min(chunk_bytes as u64) as usize;
        let mut data = vec![0; limit];
        let mut filled = 0;
        while filled < data.len() {
            match reader.read(&mut data[filled..]).await {
                Ok(0) => break,
                Ok(count) => filled += count,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(CacheError::Source(format!("CAS upload read: {error}"))),
            }
        }
        if filled == 0 {
            if remaining != 0 {
                return Err(CacheError::Protocol(format!(
                    "upload digest mismatch: expected {expected}, got {size} bytes"
                )));
            }
            let actual_hash = format!("{:x}", hash.unwrap_or_else(|| Sha256::digest([])));
            if actual_hash != expected.hash() {
                return Err(CacheError::Protocol(format!(
                    "upload digest mismatch: expected {expected}, got {actual_hash}/{size}"
                )));
            }
            permit.send(bytestream::WriteRequest {
                resource_name: resource,
                write_offset: size as i64,
                finish_write: true,
                data: Vec::new(),
            });
            return Ok(());
        }
        if filled as u64 > remaining {
            return Err(CacheError::Protocol(
                "upload exceeds declared digest size".to_owned(),
            ));
        }
        data.truncate(filled);
        permit.send(bytestream::WriteRequest {
            resource_name: std::mem::take(&mut resource),
            write_offset: size as i64,
            finish_write: false,
            data,
        });
        size += filled as u64;
    }
}

fn stopped_consuming() -> CacheError {
    CacheError::Protocol("ByteStream stopped consuming upload input".to_owned())
}

#[cfg(test)]
mod tests;
