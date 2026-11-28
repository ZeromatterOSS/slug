//! Fixed attribution state for the actual CAS verification path.
use std::time::Instant;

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
pub struct ReadbackProbe {
    elapsed_ns: [u128; 4],
    active: Option<(Phase, Instant)>,
    consumed_bytes: u64,
}

impl ReadbackProbe {
    pub(super) fn begin(&mut self, phase: Phase) {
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

    pub fn totals(&self) -> (u64, [u128; 4], Option<&'static str>) {
        let mut elapsed_ns = self.elapsed_ns;
        let waiting = self.active.map(|(phase, started)| {
            elapsed_ns[phase as usize] += started.elapsed().as_nanos();
            phase.name()
        });
        (self.consumed_bytes, elapsed_ns, waiting)
    }
}
