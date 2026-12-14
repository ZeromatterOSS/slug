use super::*;
#[derive(Debug)]
pub enum RepositoryWorkspaceBodyBuildError<E> {
    Body(Error),
    Admission(E),
}

const PENDING_BYTES: usize = (BLOCKS_PER_PAYLOAD - 1) * CHUNK;

pub struct RepositoryWorkspaceBodyBuilder {
    expected: usize,
    appended: usize,
    ends: Vec<u32>,
    payloads: Vec<Box<[u8]>>,
    routing: StarlarkHasher,
    // These working buffers are covered by the prepaid construction allowance.
    pending: Vec<u8>,
    workspace: codec::Workspace,
}
impl RepositoryWorkspaceBodyBuilder {
    pub fn storage_bytes(expected: usize) -> Result<usize, Error> {
        let count = expected.checked_add(CHUNK - 1).ok_or(Error::Storage)? / CHUNK;
        let table = table_bytes(count)?;
        add(
            add(
                size_of::<Self>(),
                table.checked_mul(2).ok_or(Error::Storage)?,
            )?,
            arc_layout(Layout::new::<PackedData>())?
                .checked_mul(2)
                .ok_or(Error::Storage)?,
        )
    }
    pub fn encoding_scratch_bytes(expected: usize) -> usize {
        let pending = if expected > CHUNK {
            expected.min(PENDING_BYTES)
        } else {
            0
        };
        codec::scratch_bound(expected.min(CHUNK)) + pending
    }
    pub fn new(expected: usize) -> Result<Self, Error> {
        Self::storage_bytes(expected)?;
        let count = expected.checked_add(CHUNK - 1).ok_or(Error::Storage)? / CHUNK;
        let mut routing = StarlarkHasher::new();
        expected.hash(&mut routing);
        Ok(Self {
            expected,
            appended: 0,
            ends: exact_buffer(count)?,
            payloads: exact_buffer(count.div_ceil(BLOCKS_PER_PAYLOAD))?,
            routing,
            pending: Vec::new(),
            workspace: codec::Workspace::default(),
        })
    }
    pub fn append<E>(
        &mut self,
        raw: &[u8],
        admit: &mut impl FnMut(usize) -> Result<(), E>,
    ) -> Result<(), RepositoryWorkspaceBodyBuildError<E>> {
        use RepositoryWorkspaceBodyBuildError as B;
        let remaining = self.expected - self.appended;
        if raw.is_empty() || raw.len() != remaining.min(CHUNK) {
            return Err(B::Body(Error::Length));
        }
        // Framing is checked before lazy scratch allocation. A refused append
        // may keep scratch, but every retry reruns encode/decode/full comparison.
        let encoded = self.workspace.encode_and_validate(raw).map_err(B::Body)?;
        let selected = if encoded.len() < raw.len() {
            encoded
        } else {
            raw
        };
        let closes_group =
            (self.ends.len() + 1) % BLOCKS_PER_PAYLOAD == 0 || raw.len() == remaining;
        let end = self.pending.len() + selected.len();
        let offset = u32::try_from(end).map_err(|_| B::Body(Error::Storage))?;
        if !closes_group && self.pending.capacity() == 0 {
            self.pending = exact_buffer(self.expected.min(PENDING_BYTES)).map_err(B::Body)?;
        }

        // Each block pays its selected bytes before copying. The exact final
        // payload has no per-block allocator header or unused capacity.
        admit(selected.len()).map_err(B::Admission)?;
        if closes_group {
            let mut payload = exact_buffer(end).map_err(B::Body)?;
            payload.extend_from_slice(&self.pending);
            payload.extend_from_slice(selected);
            self.payloads.push(payload.into_boxed_slice());
            self.pending.clear();
        } else {
            self.pending.extend_from_slice(selected);
        }
        self.ends.push(offset);
        self.routing.write(raw);
        self.appended += raw.len();
        Ok(())
    }
    pub fn finish(self) -> Result<RepositoryWorkspaceBody, Error> {
        if self.appended != self.expected {
            return Err(Error::Length);
        }
        let control = add(
            arc_layout(Layout::new::<PackedData>())?,
            table_bytes(self.ends.len())?,
        )?;
        let payload = self.payloads.iter().map(|payload| payload.len()).sum();
        let native = add(control, payload)?;
        let retained = add(control, self.expected)?;
        // Construction scratch retires before publishing the immutable owner.
        drop(self.workspace);
        drop(self.pending);
        let data = PackedData {
            logical: self.expected,
            routing: self.routing.finish_small(),
            verified_sha256: Default::default(),
            control,
            native,
            retained,
            ends: self.ends.into_boxed_slice(),
            payloads: self.payloads.into_boxed_slice(),
        };
        Ok(RepositoryWorkspaceBody(Repr::Packed(Arc::new(data))))
    }
}

fn exact_buffer<T>(capacity: usize) -> Result<Vec<T>, Error> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| Error::Allocation)?;
    if buffer.capacity() != capacity {
        return Err(Error::Storage);
    }
    Ok(buffer)
}
