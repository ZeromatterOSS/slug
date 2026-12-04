use std::future::ready;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::SeqCst;
use std::task::Context;
use std::task::Poll;

use futures::FutureExt;
use futures::task::AtomicWaker;

use super::*;

struct StreamGate {
    released: AtomicBool,
    polled: AtomicBool,
    returned: AtomicBool,
    dropped: AtomicBool,
    error: Option<&'static str>,
    waker: AtomicWaker,
}

impl StreamGate {
    fn new(released: bool, error: Option<&'static str>) -> Self {
        Self {
            released: AtomicBool::new(released),
            polled: AtomicBool::new(false),
            returned: AtomicBool::new(false),
            dropped: AtomicBool::new(false),
            error,
            waker: AtomicWaker::new(),
        }
    }

    fn release(&self) {
        self.released.store(true, SeqCst);
        self.waker.wake();
    }
}

struct ControlledRead<'a>(&'a StreamGate);

impl Future for ControlledRead<'_> {
    type Output = Result<(), CacheError>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let gate = self.0;
        gate.waker.register(context.waker());
        gate.polled.store(true, SeqCst);
        if !gate.released.load(SeqCst) {
            return Poll::Pending;
        }
        assert!(!gate.returned.swap(true, SeqCst));
        Poll::Ready(
            gate.error
                .map_or(Ok(()), |error| Err(CacheError::Protocol(error.to_owned()))),
        )
    }
}

impl Drop for ControlledRead<'_> {
    fn drop(&mut self) {
        self.0.dropped.store(true, SeqCst);
    }
}

struct Fixture {
    required: BTreeSet<ReapiDigest>,
    first_small: ReapiDigest,
    gap_small: ReapiDigest,
    streams: [ReapiDigest; 3],
}

impl Fixture {
    fn new() -> Self {
        let first_small = ReapiDigest::of_bytes(b"second");
        let gap_small = ReapiDigest::of_bytes(b"two");
        let streams = [0x20_u8, 0x50, 0x60]
            .map(|tag| ReapiDigest::new(format!("{tag:02x}{}", "0".repeat(62)), 2048).unwrap());
        assert!(first_small < streams[0] && streams[0] < gap_small && gap_small < streams[1]);
        let required = [first_small.clone(), gap_small.clone()]
            .into_iter()
            .chain(streams.iter().cloned())
            .collect();
        Self {
            required,
            first_small,
            gap_small,
            streams,
        }
    }

    fn reply(&self, group: &[&ReapiDigest], gap_missing: bool) -> proto::BatchReadBlobsResponse {
        let responses = group
            .iter()
            .rev()
            .map(|digest| {
                let (data, missing): (&[u8], bool) = if *digest == &self.first_small {
                    (b"second", false)
                } else {
                    assert_eq!(*digest, &self.gap_small);
                    (b"two", gap_missing)
                };
                proto::batch_read_blobs_response::Response {
                    digest: Some(to_proto(digest)),
                    status: Some(proto::google::rpc::Status {
                        code: if missing {
                            tonic::Code::NotFound as i32
                        } else {
                            0
                        },
                        message: if missing {
                            "gap missing".to_owned()
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    }),
                    data: data.to_vec(),
                    ..Default::default()
                }
            })
            .collect();
        proto::BatchReadBlobsResponse { responses }
    }

    fn driver<'a>(
        &'a self,
        limits: BatchLimits,
        gap_missing: bool,
        gates: &'a [StreamGate; 3],
        check_active: impl FnMut() -> io::Result<()> + Send + 'a,
    ) -> impl Future<Output = Result<(), CacheError>> + 'a {
        verify_required_in_order(
            &self.required,
            limits,
            check_active,
            move |group, _| ready(Ok(self.reply(group, gap_missing))),
            move |digest, _| {
                let index = self
                    .streams
                    .iter()
                    .position(|stream| stream == digest)
                    .unwrap();
                ControlledRead(&gates[index])
            },
        )
    }
}

#[test]
fn pair_overlaps_across_a_verified_small_and_delivers_oldest_error() {
    let fixture = Fixture::new();
    let gates = [
        StreamGate::new(false, Some("older stream")),
        StreamGate::new(true, Some("newer stream")),
        StreamGate::new(false, None),
    ];
    let mut task = Box::pin(fixture.driver(BatchLimits::new(1024, 0), false, &gates, || Ok(())));
    let mut context = Context::from_waker(futures::task::noop_waker_ref());
    assert!(task.as_mut().poll(&mut context).is_pending());
    assert!(gates[0].polled.load(SeqCst));
    assert!(gates[1].returned.load(SeqCst));
    assert!(!gates[2].polled.load(SeqCst));

    gates[0].release();
    let Poll::Ready(Err(error)) = task.as_mut().poll(&mut context) else {
        panic!("the older failure must end the pair");
    };
    assert_eq!(error.to_string(), "older stream");
    assert!(!gates[2].polled.load(SeqCst));
}

#[test]
fn older_failure_and_parent_cancellation_drop_both_inflight_reads() {
    let fixture = Fixture::new();
    for parent_cancelled in [false, true] {
        let gates = [
            StreamGate::new(false, Some("older stream")),
            StreamGate::new(false, None),
            StreamGate::new(false, None),
        ];
        let mut task =
            Box::pin(fixture.driver(BatchLimits::new(1024, 0), false, &gates, || Ok(())));
        let mut context = Context::from_waker(futures::task::noop_waker_ref());
        assert!(task.as_mut().poll(&mut context).is_pending());
        assert!(
            gates[..2]
                .iter()
                .all(|gate| gate.polled.load(SeqCst) && !gate.dropped.load(SeqCst))
        );

        if parent_cancelled {
            drop(task);
        } else {
            gates[0].release();
            assert!(matches!(
                task.as_mut().poll(&mut context),
                Poll::Ready(Err(_))
            ));
            assert!(!gates[1].returned.load(SeqCst));
            assert!(
                gates[1].dropped.load(SeqCst),
                "the pending sibling must retire before error delivery"
            );
        }
        assert!(gates[..2].iter().all(|gate| gate.dropped.load(SeqCst)));
        assert!(!gates[2].polled.load(SeqCst));
    }
}

#[test]
fn small_failures_and_unchecked_small_digests_stop_pairing() {
    let fixture = Fixture::new();
    // 300 bytes fit the first small digest but not both. The other case
    // delivers a typed eviction for the gap in the first unary reply.
    for (budget, gap_missing) in [(300, false), (1024, true)] {
        let gates = [
            StreamGate::new(false, None),
            StreamGate::new(true, None),
            StreamGate::new(true, None),
        ];
        let mut task =
            Box::pin(fixture.driver(BatchLimits::new(budget, 0), gap_missing, &gates, || Ok(())));
        let mut context = Context::from_waker(futures::task::noop_waker_ref());
        assert!(task.as_mut().poll(&mut context).is_pending());
        assert!(gates[0].polled.load(SeqCst));
        assert!(!gates[1].polled.load(SeqCst));

        gates[0].release();
        if gap_missing {
            let Poll::Ready(Err(error)) = task.as_mut().poll(&mut context) else {
                panic!("the known gap refusal must remain visible in order");
            };
            assert_eq!(error.to_string(), "CAS status 5: gap missing");
            assert!(!gates[1].polled.load(SeqCst));
        } else {
            assert!(matches!(
                task.as_mut().poll(&mut context),
                Poll::Ready(Ok(()))
            ));
            assert!(gates[1].returned.load(SeqCst));
            assert!(gates[2].returned.load(SeqCst));
        }
    }
}

#[test]
fn source_refusal_at_the_sorted_gap_retires_the_newer_read() {
    let fixture = Fixture::new();
    let gates = [
        StreamGate::new(false, None),
        StreamGate::new(false, None),
        StreamGate::new(false, None),
    ];
    let mut task = Box::pin(
        fixture.driver(BatchLimits::new(1024, 0), false, &gates, || {
            if gates[0].returned.load(SeqCst) {
                return Err(io::Error::other("original Source scope refused at the gap"));
            }
            Ok(())
        }),
    );
    let mut context = Context::from_waker(futures::task::noop_waker_ref());
    assert!(task.as_mut().poll(&mut context).is_pending());
    assert!(gates[1].polled.load(SeqCst));

    gates[0].release();
    let Poll::Ready(Err(CacheError::Source(message))) = task.as_mut().poll(&mut context) else {
        panic!("the ordered Source check must refuse before accepting the newer read");
    };
    assert_eq!(message, "original Source scope refused at the gap");
    assert!(gates[1].dropped.load(SeqCst));
    assert!(!gates[1].returned.load(SeqCst));
}

#[test]
fn pair_is_bounded_by_both_request_names() {
    let exact_instance_bytes = MAX_WIRE_BYTES / 2 - STREAM_REQUEST_OVERHEAD;
    assert!(BatchLimits::new(1024, exact_instance_bytes).pair_streams);
    assert!(!BatchLimits::new(1024, exact_instance_bytes + 1).pair_streams);
    assert!(!BatchLimits::new(1024, usize::MAX).pair_streams);
}

#[test]
fn releases_a_reader_before_ordered_delivery_and_stops_at_window_bound() {
    let required = super::tests::sized_digests([2048; STREAM_WINDOW + 2]);
    let gates: [_; STREAM_WINDOW + 2] = std::array::from_fn(|i| StreamGate::new(i > 0, None));
    let mut next = required.iter().zip(gates.iter());
    let mut task = Box::pin(verify_required_in_order(
        &required,
        BatchLimits::new(1024, 0),
        || Ok(()),
        |_, _| -> std::future::Ready<Result<proto::BatchReadBlobsResponse, CacheError>> {
            panic!("stream-only fixture")
        },
        |digest, _| {
            let (expected, gate) = next.next().unwrap();
            assert_eq!(digest, expected);
            assert!(
                gates
                    .iter()
                    .filter(|gate| { gate.polled.load(SeqCst) && !gate.dropped.load(SeqCst) })
                    .count()
                    < STREAM_READERS
            );
            ControlledRead(gate)
        },
    ));
    let mut context = Context::from_waker(futures::task::noop_waker_ref());
    assert!(task.as_mut().poll(&mut context).is_pending());
    assert!(gates[0].polled.load(SeqCst) && !gates[0].returned.load(SeqCst));
    assert!(
        gates[1..STREAM_WINDOW]
            .iter()
            .all(|gate| gate.returned.load(SeqCst) && gate.dropped.load(SeqCst))
    );
    assert!(
        gates[STREAM_WINDOW..]
            .iter()
            .all(|gate| !gate.polled.load(SeqCst))
    );
    gates[0].release();
    assert!(matches!(
        task.as_mut().poll(&mut context),
        Poll::Ready(Ok(()))
    ));
    assert!(
        gates
            .iter()
            .all(|gate| gate.returned.load(SeqCst) && gate.dropped.load(SeqCst))
    );
}

#[test]
fn largest_read_can_finish_first_and_older_pending_failures_still_win() {
    const LARGEST: usize = STREAM_WINDOW - 2;
    let mut sizes = [4096; LARGEST + 2];
    sizes[1] = 8192;
    sizes[LARGEST] = 32768;
    let required = super::tests::sized_digests(sizes);
    let gates: [_; LARGEST + 2] = std::array::from_fn(|index| match index {
        1 => StreamGate::new(true, Some("older pending stream")),
        LARGEST => StreamGate::new(true, Some("largest stream")),
        _ => StreamGate::new(false, None),
    });
    let mut dispatch = [0, LARGEST, 1].into_iter();
    let mut task = Box::pin(verify_required_in_order(
        &required,
        BatchLimits::new(1024, 0),
        || Ok(()),
        |_, _| -> std::future::Ready<Result<proto::BatchReadBlobsResponse, CacheError>> {
            panic!("stream-only fixture")
        },
        |digest, _| {
            let index = required.iter().position(|known| known == digest).unwrap();
            assert_eq!(Some(index), dispatch.next());
            ControlledRead(&gates[index])
        },
    ));
    let mut context = Context::from_waker(futures::task::noop_waker_ref());
    assert!(task.as_mut().poll(&mut context).is_pending());
    assert!(gates[1].returned.load(SeqCst) && gates[LARGEST].returned.load(SeqCst));
    assert!(!gates[LARGEST + 1].polled.load(SeqCst));
    gates[0].release();
    let Poll::Ready(Err(error)) = task.as_mut().poll(&mut context) else {
        panic!("the earlier stream failure must be reported first");
    };
    assert_eq!(error.to_string(), "older pending stream");
}

#[test]
fn paired_batches_defer_newer_transport_and_member_failures_past_older_stream() {
    let fixture = Fixture::new();
    for transport_failure in [false, true] {
        for stream_failure in [false, true] {
            let batches = [StreamGate::new(false, None), StreamGate::new(true, None)];
            let stream = StreamGate::new(false, stream_failure.then_some("older stream"));
            let mut task = Box::pin(verify_required_in_order(
                &fixture.required,
                BatchLimits::new(300, 0),
                || Ok(()),
                |group, _| {
                    assert_eq!(group.len(), 1);
                    let newer = group[0] == &fixture.gap_small;
                    let reply = fixture.reply(group, newer);
                    ControlledRead(&batches[usize::from(newer)]).map(move |result| {
                        result?;
                        if newer && transport_failure {
                            return Err(CacheError::Transport(tonic::Status::unavailable(
                                "newer batch transport",
                            )));
                        }
                        Ok(reply)
                    })
                },
                |digest, _| {
                    assert_eq!(digest, &fixture.streams[0]);
                    assert!(batches.iter().all(|batch| batch.dropped.load(SeqCst)));
                    ControlledRead(&stream)
                },
            ));
            let mut context = Context::from_waker(futures::task::noop_waker_ref());
            assert!(task.as_mut().poll(&mut context).is_pending());
            assert!(batches[0].polled.load(SeqCst));
            assert!(batches[1].returned.load(SeqCst));
            assert!(!stream.polled.load(SeqCst));
            batches[0].release();
            assert!(task.as_mut().poll(&mut context).is_pending());
            assert!(stream.polled.load(SeqCst));
            stream.release();
            let Poll::Ready(Err(error)) = task.as_mut().poll(&mut context) else {
                panic!("the sorted failure must end verification");
            };
            if stream_failure {
                assert_eq!(error.to_string(), "older stream");
            } else if transport_failure {
                assert!(
                    matches!(error, CacheError::Transport(status) if status.message() == "newer batch transport")
                );
            } else {
                assert_eq!(error.to_string(), "CAS status 5: gap missing");
            }
        }
    }
}

#[test]
fn paired_batches_retire_on_parent_cancel_older_failure_and_source_refusal() {
    let fixture = Fixture::new();
    for (parent_cancelled, corrupt_older, scope_refused) in [
        (true, false, false),
        (false, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let older_error =
            (!parent_cancelled && !corrupt_older && !scope_refused).then_some("older batch failed");
        let batches = [
            StreamGate::new(false, older_error),
            StreamGate::new(false, None),
        ];
        let mut task = Box::pin(verify_required_in_order(
            &fixture.required,
            BatchLimits::new(300, 0),
            || {
                if scope_refused && batches[0].returned.load(SeqCst) {
                    return Err(io::Error::other("Source refused during verification"));
                }
                Ok(())
            },
            |group, _| {
                let newer = group[0] == &fixture.gap_small;
                let mut reply = fixture.reply(group, false);
                if !newer && corrupt_older {
                    reply.responses[0].data[0] ^= 1;
                }
                ControlledRead(&batches[usize::from(newer)])
                    .map(move |result| result.map(|_| reply))
            },
            |_, _| -> std::future::Ready<Result<(), CacheError>> {
                panic!("an earlier refusal prevents dispatching streams")
            },
        ));
        let mut context = Context::from_waker(futures::task::noop_waker_ref());
        assert!(task.as_mut().poll(&mut context).is_pending());
        assert!(batches.iter().all(|batch| batch.polled.load(SeqCst)));
        if parent_cancelled {
            drop(task);
        } else {
            batches[0].release();
            let Poll::Ready(Err(error)) = task.as_mut().poll(&mut context) else {
                panic!("the older failure must retire the newer batch");
            };
            if corrupt_older {
                assert!(error.to_string().starts_with("download digest mismatch:"));
            } else if scope_refused {
                assert!(
                    matches!(error, CacheError::Source(message) if message == "Source refused during verification")
                );
            } else {
                assert_eq!(error.to_string(), "older batch failed");
            }
        }
        assert!(batches.iter().all(|batch| batch.dropped.load(SeqCst)));
        assert!(!batches[1].returned.load(SeqCst));
    }
}

#[test]
fn unary_pair_respects_combined_request_cap() {
    let exact = MAX_WIRE_BYTES / 2 - INSTANCE_OVERHEAD - MAX_BATCH_DIGESTS * DIGEST_OVERHEAD;
    assert!(BatchLimits::new(300, exact).pair_batches);
    assert!(!BatchLimits::new(300, exact + 1).pair_batches);
    assert!(!BatchLimits::new(300, usize::MAX).pair_batches);
}
