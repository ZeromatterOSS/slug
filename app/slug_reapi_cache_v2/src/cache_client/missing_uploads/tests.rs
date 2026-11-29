use super::*;

fn response(blob: &ReapiBlob) -> proto::batch_update_blobs_response::Response {
    proto::batch_update_blobs_response::Response {
        digest: Some(to_proto(blob.digest())),
        status: Some(proto::google::rpc::Status::default()),
    }
}

#[test]
fn upload_results_are_matched_by_digest_and_fail_in_request_order() {
    let first = ReapiBlob::from_bytes(b"first".to_vec());
    let second = ReapiBlob::from_bytes(b"second".to_vec());
    let requested = [&first, &second];
    let mut reply = proto::BatchUpdateBlobsResponse {
        responses: vec![response(&second), response(&first)],
    };
    validate_upload_response(&requested, &reply).unwrap();

    for (item, message) in reply.responses.iter_mut().zip(["second", "first"]) {
        let status = item.status.as_mut().unwrap();
        status.code = 8;
        status.message = message.to_owned();
    }
    assert!(matches!(
        validate_upload_response(&requested, &reply),
        Err(CacheError::Protocol(detail)) if detail == "CAS status 8: first"
    ));
}

#[test]
fn uploads_require_complete_unique_digest_and_status_correspondence() {
    let first = ReapiBlob::from_bytes(b"first".to_vec());
    let second = ReapiBlob::from_bytes(b"second".to_vec());
    let unrelated = ReapiBlob::from_bytes(b"unrelated".to_vec());
    let requested = [&first, &second];
    let first = response(&first);
    let second = response(&second);
    for responses in [
        vec![first.clone()],
        vec![first.clone(), second.clone(), second.clone()],
        vec![first.clone(), first.clone()],
        vec![first.clone(), response(&unrelated)],
        vec![
            first.clone(),
            proto::batch_update_blobs_response::Response {
                digest: None,
                ..second.clone()
            },
        ],
        vec![
            first,
            proto::batch_update_blobs_response::Response {
                status: None,
                ..second
            },
        ],
    ] {
        let reply = proto::BatchUpdateBlobsResponse { responses };
        assert!(matches!(
            validate_upload_response(&requested, &reply),
            Err(CacheError::Protocol(_))
        ));
    }
}
