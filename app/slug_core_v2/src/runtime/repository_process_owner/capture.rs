//! Actual bounded output capture. EINTR/WouldBlock/EOF behavior derives from
//! the former repository_process.rs capture_bounded_with at aa86aee9e.
pub(super) use slug_bzlmod_v2::REPOSITORY_EXECUTE_STREAM_BYTES as STREAM_LIMIT;

use super::*;
pub(super) const QUIET_CAPTURE_BYTES: usize = 512;
const STREAM_CAPTURE_BYTES: usize = 2 * STREAM_LIMIT + QUIET_CAPTURE_BYTES;
const OUTPUT_COPY_BYTES: usize = 2 * STREAM_LIMIT;
pub(super) struct Captures {
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    pub(super) out_eof: bool,
    pub(super) err_eof: bool,
    stream_limit: usize,
    credit: resources::ResourceCredit,
}
impl Captures {
    pub(super) fn new(
        resources: &Arc<RepositoryRootResources>,
        mode: RunMode,
    ) -> Result<Self, PhysicalRootError> {
        // Setup and finalization have no payload streams. Their scratch read
        // uses the existing owner thread stack, and no stream Vec is allocated.
        let (stream_limit, capture_bytes) = if mode.has_payload() {
            (STREAM_LIMIT, STREAM_CAPTURE_BYTES)
        } else {
            (0, QUIET_CAPTURE_BYTES)
        };
        let credit = resources.reserve(capture_bytes, 0, 0)?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        stdout
            .try_reserve_exact(stream_limit)
            .map_err(|_| PhysicalRootError::Resource)?;
        stderr
            .try_reserve_exact(stream_limit)
            .map_err(|_| PhysicalRootError::Resource)?;
        if stdout.capacity() > stream_limit || stderr.capacity() > stream_limit {
            return Err(PhysicalRootError::Resource);
        }
        Ok(Self {
            stdout,
            stderr,
            out_eof: false,
            err_eof: false,
            stream_limit,
            credit,
        })
    }
    pub(super) fn drain(&mut self, fd: BorrowedFd<'_>, stderr: bool) -> io::Result<()> {
        self.drain_with(stderr, |scratch| {
            let n =
                unsafe { libc::read(fd.as_raw_fd(), scratch.as_mut_ptr().cast(), scratch.len()) };
            if n < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(n as usize)
            }
        })
    }
    pub(super) fn drain_with(
        &mut self,
        stderr: bool,
        mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<()> {
        let (bytes, eof) = if stderr {
            (&mut self.stderr, &mut self.err_eof)
        } else {
            (&mut self.stdout, &mut self.out_eof)
        };
        if *eof {
            return Ok(());
        }
        let mut scratch = [0u8; 8192];
        let scratch = if self.stream_limit == 0 {
            &mut scratch[..1]
        } else {
            &mut scratch[..]
        };
        for _ in 0..16 {
            let n = match read(scratch) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            };
            if n == 0 {
                *eof = true;
                return Ok(());
            }
            if self.stream_limit == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "repository setup emitted unexpected output",
                ));
            }
            if n > scratch.len() || n > self.stream_limit - bytes.len() {
                return Err(io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    "repository process output limit",
                ));
            }
            bytes.extend_from_slice(&scratch[..n]);
        }
        Ok(())
    }
    fn take_output_copy_credit(
        &mut self,
        mode: RunMode,
        control: &mut resources::ResourceCredit,
    ) -> Result<(), PhysicalRootError> {
        if mode.plan_retained_bytes() < OUTPUT_COPY_BYTES {
            return Err(PhysicalRootError::Resource);
        }
        let bytes = control.split_retained_bytes(OUTPUT_COPY_BYTES)?;
        if let Err((_, bytes)) = self.credit.bytes.try_absorb(bytes) {
            control
                .bytes
                .try_absorb(bytes)
                .map_err(|_| PhysicalRootError::Resource)?;
            return Err(PhysicalRootError::Resource);
        }
        Ok(())
    }

    fn retire_plan_credit(
        &mut self,
        mode: RunMode,
        control: &mut resources::ResourceCredit,
    ) -> Result<(), PhysicalRootError> {
        if mode.has_payload() {
            self.take_output_copy_credit(mode, control)?;
        }
        control.shrink_retained_to(super::POST_REAP_CONTROL_BYTES)
    }

    pub(super) fn finish(
        mut self,
        code: i32,
        plan: RunPlan,
        request: Option<Arc<CoveredWorkspaceRequest>>,
        root: RootIdentity,
        _proof: super::lifecycle::NamespaceReaped,
        control: &mut resources::ResourceCredit,
    ) -> Result<ReapedCapture, PhysicalRootError> {
        let (mode, nonce) = (plan.mode, plan.nonce);
        // Actual namespace and monitor reap retire helper copies. Drop the
        // parent's plan before transferring the output-copy allowance and
        // returning the remaining plan credit to post-reap verification.
        drop(plan);
        self.retire_plan_credit(mode, control)?;
        Ok(ReapedCapture {
            stdout: self.stdout,
            stderr: self.stderr,
            code,
            binding: ReapedBinding {
                request,
                root,
                mode,
                nonce,
            },
            credit: self.credit,
        })
    }
}

/// Constructed only by the owned native driver after actual all-child reap,
/// PID1 death, monitor reap and stream EOF. No immutable result injection seam.
pub(in crate::runtime::repository_physical_root) struct ReapedCapture {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    code: i32,
    binding: ReapedBinding,
    credit: resources::ResourceCredit,
}
impl ReapedCapture {
    pub(in crate::runtime::repository_physical_root) fn binding(&self) -> &ReapedBinding {
        &self.binding
    }
    pub(in crate::runtime::repository_physical_root) fn return_code(&self) -> i32 {
        self.code
    }
    pub(in crate::runtime::repository_physical_root) fn stdout(&self) -> &[u8] {
        &self.stdout
    }
    pub(in crate::runtime::repository_physical_root) fn stderr(&self) -> &[u8] {
        &self.stderr
    }
    pub(in crate::runtime::repository_physical_root) fn into_result(
        mut self,
    ) -> Result<
        (
            slug_bzlmod_v2::RepositoryExecuteResult,
            ReapedBinding,
            resources::ResourceCredit,
        ),
        PhysicalRootError,
    > {
        let stream_bytes = |bytes: &[u8]| -> Result<usize, PhysicalRootError> {
            let (layout, _) = std::alloc::Layout::new::<[usize; 2]>()
                .extend(std::alloc::Layout::for_value(bytes))
                .map_err(|_| PhysicalRootError::Resource)?;
            Ok(layout.pad_to_align().size())
        };
        let retained = add(
            QUIET_CAPTURE_BYTES,
            add(stream_bytes(&self.stdout)?, stream_bytes(&self.stderr)?)?,
        )?;
        let stdout: Arc<[u8]> = std::mem::take(&mut self.stdout).into();
        let stderr: Arc<[u8]> = std::mem::take(&mut self.stderr).into();
        // Both mutable stream allocations have retired. Keep the exact Arc
        // layouts and fixed controls covered until the successor transcript
        // admits these output owners.
        self.credit.shrink_retained_to(retained)?;
        Ok((
            slug_bzlmod_v2::RepositoryExecuteResult::new(self.code, stdout, stderr),
            self.binding,
            self.credit,
        ))
    }
}

#[cfg(test)]
#[test]
fn payload_capture_reuses_retired_plan_credit_at_exact_limit() {
    const BANK: usize = 16 * 1024 * 1024;
    const SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(BANK, 1, 1).unwrap())
            .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    let mode = RunMode::FirstExecute;
    let control_bytes = super::control_bytes(mode);
    let mut control = resources.reserve(control_bytes, 0, 0).unwrap();
    let pressure = resources
        .reserve(BANK - baseline - control_bytes - STREAM_CAPTURE_BYTES, 0, 0)
        .unwrap();
    let extra = resources.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        Captures::new(&resources, mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested,
            limit,
        }) if used == (BANK - STREAM_CAPTURE_BYTES + 1) as u64
            && requested == STREAM_CAPTURE_BYTES as u64
            && limit == BANK as u64
    ));
    drop(extra);

    let mut captures = Captures::new(&resources, mode).unwrap();
    assert_eq!(resources.snapshot().retained_bytes, BANK);
    assert_eq!(captures.credit.bytes.charged_bytes(), STREAM_CAPTURE_BYTES);
    captures.retire_plan_credit(mode, &mut control).unwrap();

    let released = mode.plan_retained_bytes() - OUTPUT_COPY_BYTES;
    assert_eq!(released, 6 * 1024 * 1024);
    assert_eq!(resources.snapshot().retained_bytes, BANK - released);
    assert_eq!(
        control.bytes.charged_bytes(),
        super::POST_REAP_CONTROL_BYTES
    );
    assert_eq!(
        captures.credit.bytes.charged_bytes(),
        4 * 1024 * 1024 + QUIET_CAPTURE_BYTES,
    );

    // The post-reap snapshot fits on the original bank while the worker
    // control, stream buffers and immutable output allowance are all live.
    let fill = resources.reserve(released - SNAPSHOT_BYTES, 0, 0).unwrap();
    let snapshot = resources.reserve(SNAPSHOT_BYTES, 0, 0).unwrap();
    assert!(matches!(
        resources.reserve(1, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used, requested: 1, limit,
        }) if used == BANK as u64 && limit == BANK as u64
    ));
    drop((snapshot, fill, control, captures, pressure));
    assert_eq!(resources.snapshot().retained_bytes, baseline);

    let mode = RunMode::FinalizeProjectedArchiveLower;
    let mut control = resources.reserve(super::control_bytes(mode), 0, 0).unwrap();
    let mut captures = Captures::new(&resources, mode).unwrap();
    let initial = resources.snapshot().retained_bytes;
    captures.retire_plan_credit(mode, &mut control).unwrap();
    assert_eq!(
        resources.snapshot().retained_bytes,
        initial - mode.plan_retained_bytes()
    );
    assert_eq!(captures.credit.bytes.charged_bytes(), QUIET_CAPTURE_BYTES);
    assert_eq!(
        control.bytes.charged_bytes(),
        super::POST_REAP_CONTROL_BYTES
    );
    drop((control, captures));
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}

/// A full structural request and exact physical generation, coupled to real
/// namespace quiescence. Neither a numeric index nor a digest can replace it.
pub(in crate::runtime::repository_physical_root) struct ReapedBinding {
    request: Option<Arc<CoveredWorkspaceRequest>>,
    root: RootIdentity,
    mode: RunMode,
    nonce: [u8; 16],
}
impl ReapedBinding {
    pub(in crate::runtime::repository_physical_root) fn verify_attempt(
        &self,
        request: &RepositoryWorkspaceRequest,
        root: RootIdentity,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        self.verify(request, root)?;
        if &self.nonce != nonce {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn verify(
        &self,
        request: &RepositoryWorkspaceRequest,
        root: RootIdentity,
    ) -> Result<(), PhysicalRootError> {
        if !self.mode.has_payload()
            || self.request.as_deref().map(|covered| covered.request()) != Some(request)
            || self.root != root
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn verify_initialize(
        &self,
        root: RootIdentity,
        mode: RunMode,
    ) -> Result<(), PhysicalRootError> {
        if !mode.is_initialize() || self.mode != mode || self.request.is_some() || self.root != root
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn verify_finalize(
        &self,
        root: RootIdentity,
        mode: RunMode,
    ) -> Result<(), PhysicalRootError> {
        if !mode.is_finalize() || self.mode != mode || self.request.is_some() || self.root != root {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn verify_selected_attachment(
        &self,
        root: RootIdentity,
        mode: RunMode,
    ) -> Result<(), PhysicalRootError> {
        if !mode.selected_workspace()
            || self.mode != mode
            || self.request.is_some()
            || self.root != root
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn verify_selected_attempt(
        &self,
        root: RootIdentity,
        mode: RunMode,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        self.verify_selected_attachment(root, mode)?;
        if &self.nonce != nonce {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn verify_finalize_attempt(
        &self,
        root: RootIdentity,
        mode: RunMode,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        self.verify_finalize(root, mode)?;
        if &self.nonce != nonce {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn reaped_result_retires_stream_buffers_at_exact_snapshot_capacity() {
    const BANK: usize = 8 << 20;
    // The streams are each full and aligned. Their four Arc reference
    // counts and the fixed control are the only extra retained bytes.
    const ARC_HEADERS: usize = std::mem::size_of::<[usize; 4]>();
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(BANK, 1, 1).unwrap())
            .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    let pressure = resources
        .reserve(
            BANK - baseline - STREAM_CAPTURE_BYTES - OUTPUT_COPY_BYTES - ARC_HEADERS,
            0,
            0,
        )
        .unwrap();
    let mode = RunMode::FirstExecute;
    let mut captures = Captures::new(&resources, mode).unwrap();
    captures.stdout.resize(STREAM_LIMIT, 0x9e);
    captures.stderr.resize(STREAM_LIMIT, 0xb7);
    let mut copy = resources.reserve(OUTPUT_COPY_BYTES, 0, 0).unwrap();
    captures.take_output_copy_credit(mode, &mut copy).unwrap();
    assert_eq!(resources.snapshot().retained_bytes, BANK - ARC_HEADERS);
    let capture = ReapedCapture {
        stdout: captures.stdout,
        stderr: captures.stderr,
        code: 7,
        // This unit test covers the allocation handoff. Native completion
        // independently checks the reaped request binding.
        binding: ReapedBinding {
            request: None,
            root: RootIdentity {
                device: 1,
                inode: 2,
                mount: 3,
            },
            mode,
            nonce: [0; 16],
        },
        credit: captures.credit,
    };
    let (result, binding, credit) = capture.into_result().unwrap();
    assert_eq!(
        credit.bytes.charged_bytes(),
        2 * STREAM_LIMIT + ARC_HEADERS + QUIET_CAPTURE_BYTES
    );
    assert_eq!(result.return_code(), 7);
    assert_eq!(result.stdout().len(), STREAM_LIMIT);
    assert_eq!(result.stderr().len(), STREAM_LIMIT);
    assert!(result.stdout().iter().all(|&byte| byte == 0x9e));
    assert!(result.stderr().iter().all(|&byte| byte == 0xb7));

    assert!(matches!(
        resources.reserve(OUTPUT_COPY_BYTES + 1, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested,
            limit,
        }) if used == (BANK - OUTPUT_COPY_BYTES) as u64
            && requested == (OUTPUT_COPY_BYTES + 1) as u64
            && limit == BANK as u64
    ));
    let scratch = resources.reserve(OUTPUT_COPY_BYTES, 0, 0).unwrap();
    assert_eq!(resources.snapshot().retained_bytes, BANK);
    drop((result, binding, credit, scratch, copy, pressure));
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}
