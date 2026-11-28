//! Fixed attribution state for the actual CAS verification path.
use std::time::Instant;

use sha2::Digest as _;
use sha2::Sha256;

use super::ReapiDigest;

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Batch = 0,
    StreamOpen = 1,
    StreamBody = 2,
    SizeAndSha = 3,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Batch => "batch",
            Self::StreamOpen => "stream_open",
            Self::StreamBody => "stream_body",
            Self::SizeAndSha => "size_sha",
        }
    }
}

#[derive(Default)]
pub(super) struct ReadTiming {
    elapsed_ns: [u128; 4],
    active: Option<(Phase, Instant)>,
    consumed_bytes: u64,
    rpc_started: bool,
    pub(super) rpc_ended: bool,
    verified: [u64; 2],
}

impl ReadTiming {
    pub(super) fn begin(&mut self, phase: Phase) {
        self.rpc_started |= matches!(phase, Phase::Batch | Phase::StreamOpen);
        self.active = Some((phase, Instant::now()));
    }

    pub(super) fn end(&mut self) {
        if let Some((phase, started)) = self.active.take() {
            self.elapsed_ns[phase as usize] += started.elapsed().as_nanos();
        }
    }

    pub(super) fn consumed(&mut self, bytes: usize) {
        self.consumed_bytes += bytes as u64;
    }

    pub(super) fn verified(&mut self, digest: &ReapiDigest) {
        self.verified[0] += 1;
        self.verified[1] += digest.size_bytes();
    }

    fn durations(&self) -> ([u128; 4], Option<&'static str>) {
        let mut elapsed_ns = self.elapsed_ns;
        let waiting = self.active.map(|(phase, started)| {
            elapsed_ns[phase as usize] += started.elapsed().as_nanos();
            phase.name()
        });
        (elapsed_ns, waiting)
    }
}

pub struct ReadbackPlan {
    pub required: [[u128; 2]; 2],
    pub required_sha256: String,
    pub planned_rpcs: [usize; 2],
    pub group_shape_sha256: String,
    pub limits: [u64; 2],
}

struct ActiveRead {
    route: usize,
    start: usize,
    count: usize,
    declared_bytes: u64,
    identity: String,
    timing: ReadTiming,
}

#[derive(Default)]
pub struct ReadbackProbe {
    reads: [[u128; 5]; 2],
    rpcs: [[usize; 2]; 2],
    read_ns: [[u128; 4]; 2],
    active: Option<ActiveRead>,
}

impl ReadbackProbe {
    pub(super) fn begin(&mut self, route: usize, digests: &[&ReapiDigest]) -> &mut ReadTiming {
        let start = (self.reads[0][0] + self.reads[1][0]) as usize;
        let declared_bytes = digests.iter().map(|digest| digest.size_bytes()).sum();
        let identity = if route == 0 {
            let mut fingerprint = Sha256::new();
            fingerprint.update(b"slug-wp425-cas-batch-v1");
            for digest in digests {
                digest_row(&mut fingerprint, route, digest);
            }
            format!("{:x}", fingerprint.finalize())
        } else {
            digests[0].to_string()
        };
        self.reads[route][0] += digests.len() as u128;
        self.reads[route][1] += u128::from(declared_bytes);
        &mut self
            .active
            .insert(ActiveRead {
                route,
                start,
                count: digests.len(),
                declared_bytes,
                identity,
                timing: ReadTiming::default(),
            })
            .timing
    }

    pub(super) fn finish(&mut self) {
        let read = self
            .active
            .take()
            .expect("completed operation has active attribution");
        self.absorb(&read);
    }

    fn absorb(&mut self, read: &ActiveRead) -> Option<&'static str> {
        let totals = &mut self.reads[read.route];
        totals[2] += u128::from(read.timing.verified[0]);
        totals[3] += u128::from(read.timing.verified[1]);
        totals[4] += u128::from(read.timing.consumed_bytes);
        self.rpcs[read.route][0] += usize::from(read.timing.rpc_started);
        self.rpcs[read.route][1] += usize::from(read.timing.rpc_ended);
        let (elapsed, waiting) = read.timing.durations();
        for (total, interval) in self.read_ns[read.route].iter_mut().zip(elapsed) {
            *total += interval;
        }
        waiting
    }

    pub fn write_report(&mut self, row: &mut String) -> std::fmt::Result {
        use std::fmt::Write as _;

        let active = self.active.take().map(|read| {
            let waiting = self.absorb(&read);
            (read, waiting)
        });
        write!(
            row,
            ",\"reads\":{:?},\"rpcs\":{:?},\"read_ns\":{:?},\"active\":",
            self.reads, self.rpcs, self.read_ns,
        )?;
        if let Some((read, waiting)) = active {
            write!(
                row,
                "{{\"route\":{},\"start\":{},\"count\":{},\"declared_bytes\":{},\"identity\":\"{}\",\"verified\":{:?},\"consumed\":{},\"waiting\":",
                read.route,
                read.start,
                read.count,
                read.declared_bytes,
                read.identity,
                read.timing.verified,
                read.timing.consumed_bytes,
            )?;
            if let Some(phase) = waiting {
                write!(row, "\"{phase}\"")?;
            } else {
                row.push_str("null");
            }
            row.push('}');
        } else {
            row.push_str("null");
        }
        Ok(())
    }
}

pub(super) fn digest_row(hash: &mut Sha256, route: usize, digest: &ReapiDigest) {
    hash.update([route as u8]);
    hash.update(digest.hash().as_bytes());
    hash.update(digest.size_bytes().to_be_bytes());
}
