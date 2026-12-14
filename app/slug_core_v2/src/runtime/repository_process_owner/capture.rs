//! Actual bounded output capture. EINTR/WouldBlock/EOF behavior derives from
//! the former repository_process.rs capture_bounded_with at aa86aee9e.
use std::os::unix::fs::FileExt;

pub(super) use slug_bzlmod_v2::REPOSITORY_EXECUTE_STREAM_BYTES as STREAM_LIMIT;

use super::*;

pub(super) const QUIET_CAPTURE_BYTES: usize = 512;
const STREAM_SEALS: libc::c_int =
    libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;

pub(super) fn payload_backing_bytes() -> Result<u64, PhysicalRootError> {
    // SAFETY: _SC_PAGESIZE is a read-only sysconf selector.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    u64::try_from(page)
        .ok()
        .filter(|&page| page != 0)
        .and_then(|page| (STREAM_LIMIT as u64).checked_next_multiple_of(page))
        .and_then(|bytes| bytes.checked_mul(2))
        .ok_or(PhysicalRootError::Resource)
}

#[derive(Default)]
struct Stream {
    file: Option<File>,
    len: usize,
}
impl Stream {
    fn open() -> io::Result<Self> {
        // Parent-only anonymous backing. The spawn descriptor plan does not
        // include it and CLOEXEC also closes it in unrelated execs.
        // SAFETY: memfd_create receives a valid NUL-terminated name.
        let fd = unsafe {
            libc::memfd_create(
                c"slug-repository-stream".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a successful memfd_create returns an owned descriptor.
        let file = unsafe { File::from_raw_fd(fd) };
        Ok(Self {
            file: Some(file),
            len: 0,
        })
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.file
            .as_ref()
            .ok_or_else(|| io::Error::other("missing repository stream backing"))?
            .write_all_at(bytes, self.len as u64)?;
        self.len += bytes.len();
        Ok(())
    }

    // A private driver-only writer is consumed before any readback bytes
    // escape to the result owner. The caller has prepaid the destination.
    fn read(self) -> Result<Option<Arc<[u8]>>, PhysicalRootError> {
        let Some(file) = self.file else {
            return Ok(None);
        };
        // SAFETY: fcntl accesses the live owned memfd with supported seals.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, STREAM_SEALS) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        if file.metadata()?.len() != self.len as u64 {
            return Err(failure("repository stream backing length changed"));
        }
        let mut slots = Arc::<[u8]>::new_uninit_slice(self.len);
        Arc::get_mut(&mut slots)
            .expect("unpublished stream has a unique owner")
            .fill(std::mem::MaybeUninit::new(0));
        // SAFETY: every u8 is initialized before read_exact_at borrows it.
        let mut bytes = unsafe { slots.assume_init() };
        file.read_exact_at(
            Arc::get_mut(&mut bytes).expect("unpublished stream has a unique owner"),
            0,
        )?;
        Ok(Some(bytes))
    }
}

fn stream_arc_bytes(len: usize) -> Result<usize, PhysicalRootError> {
    let data = std::alloc::Layout::array::<u8>(len).map_err(|_| PhysicalRootError::Resource)?;
    let (layout, _) = std::alloc::Layout::new::<[usize; 2]>()
        .extend(data)
        .map_err(|_| PhysicalRootError::Resource)?;
    Ok(layout.pad_to_align().size())
}

pub(super) fn payload_readback_allowance() -> Result<usize, PhysicalRootError> {
    output_bytes(STREAM_LIMIT, STREAM_LIMIT)
}

fn output_bytes(stdout: usize, stderr: usize) -> Result<usize, PhysicalRootError> {
    add(stream_arc_bytes(stdout)?, stream_arc_bytes(stderr)?)
}

pub(super) struct Captures {
    stdout: Stream,
    stderr: Stream,
    pub(super) out_eof: bool,
    pub(super) err_eof: bool,
    stream_limit: usize,
    // Both files close before their descriptor and backing credit retires.
    credit: resources::ResourceCredit,
}
impl Captures {
    pub(super) fn new(
        resources: &Arc<RepositoryRootResources>,
        mode: RunMode,
    ) -> Result<Self, PhysicalRootError> {
        let (stream_limit, fds, backing) = if mode.has_payload() {
            (STREAM_LIMIT, 2, payload_backing_bytes()?)
        } else {
            (0, 0, 0)
        };
        let credit = resources.reserve(QUIET_CAPTURE_BYTES, fds, backing)?;
        let (stdout, stderr) = if mode.has_payload() {
            (Stream::open()?, Stream::open()?)
        } else {
            (Stream::default(), Stream::default())
        };
        Ok(Self {
            stdout,
            stderr,
            out_eof: false,
            err_eof: false,
            stream_limit,
            credit,
        })
    }

    #[cfg(test)]
    pub(super) fn stream_len(&self, stderr: bool) -> usize {
        if stderr {
            self.stderr.len
        } else {
            self.stdout.len
        }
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
            if n > scratch.len() || n > self.stream_limit - bytes.len {
                return Err(io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    if stderr {
                        "repository process stderr output limit"
                    } else {
                        "repository process stdout output limit"
                    },
                ));
            }
            bytes.append(&scratch[..n])?;
        }
        Ok(())
    }
    fn take_output_credit(
        &mut self,
        control: &mut resources::ResourceCredit,
    ) -> Result<(), PhysicalRootError> {
        // Transfer the exact Arc layouts from the dead RunPlan before readback.
        let output_bytes = output_bytes(self.stdout.len, self.stderr.len)?;
        let available = control
            .bytes
            .charged_bytes()
            .checked_sub(super::POST_REAP_CONTROL_BYTES)
            .ok_or(PhysicalRootError::Resource)?;
        if output_bytes > available {
            return Err(PhysicalRootError::Resource);
        }
        let bytes = control.split_retained_bytes(output_bytes)?;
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
        control_bytes: usize,
    ) -> Result<(), PhysicalRootError> {
        if mode.has_payload() {
            self.take_output_credit(control)?;
        }
        control.shrink_retained_to(control_bytes)
    }

    fn read_reaped(
        mut self,
    ) -> Result<
        (
            Option<Arc<[u8]>>,
            Option<Arc<[u8]>>,
            resources::ResourceCredit,
        ),
        PhysicalRootError,
    > {
        if !self.out_eof || !self.err_eof {
            return Err(failure("repository streams lack EOF"));
        }
        let stdout = self.stdout.read()?;
        let stderr = self.stderr.read()?;
        self.credit.retain_descriptor_slots(0)?;
        self.credit.refund_backing_above(0)?;
        Ok((stdout, stderr, self.credit))
    }

    pub(super) fn finish(
        mut self,
        completion: super::ProcessCompletion,
        plan: RunPlan,
        request: Option<Arc<CoveredWorkspaceRequest>>,
        root: RootIdentity,
        proof: super::lifecycle::NamespaceReaped,
        custody: Option<(super::custody::Armed<'_>, super::custody::Wait<'_>)>,
        control: &mut resources::ResourceCredit,
        control_bytes: usize,
    ) -> Result<ReapedCapture, PhysicalRootError> {
        let (mode, nonce) = (plan.mode, plan.nonce);
        let code = completion.reaped_code(mode)?;
        if let Some((permit, _)) = &custody {
            permit.check_plan(&plan)?;
        }
        // Actual namespace and monitor reap retire helper copies. Drop the
        // parent's plan before transferring the readback allowance and
        // returning the remaining plan credit to post-reap verification.
        drop(plan);
        self.retire_plan_credit(mode, control, control_bytes)?;
        let (stdout, stderr, credit) = self.read_reaped()?;
        if let Some((permit, wait)) = custody {
            permit.close(proof, wait)?;
        }
        Ok(ReapedCapture {
            stdout,
            stderr,
            code,
            binding: ReapedBinding {
                request,
                root,
                mode,
                nonce,
            },
            credit,
        })
    }
}

/// Constructed only by the owned native driver after actual all-child reap,
/// PID1 death, monitor reap and stream EOF. No immutable result injection seam.
pub(in crate::runtime::repository_physical_root) struct ReapedCapture {
    stdout: Option<Arc<[u8]>>,
    stderr: Option<Arc<[u8]>>,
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
        self.stdout.as_deref().unwrap_or_default()
    }
    pub(in crate::runtime::repository_physical_root) fn stderr(&self) -> &[u8] {
        self.stderr.as_deref().unwrap_or_default()
    }
    pub(in crate::runtime::repository_physical_root) fn into_result(
        self,
    ) -> Result<
        (
            slug_bzlmod_v2::RepositoryExecuteResult,
            ReapedBinding,
            resources::ResourceCredit,
        ),
        PhysicalRootError,
    > {
        let (Some(stdout), Some(stderr)) = (self.stdout, self.stderr) else {
            return Err(failure("missing reaped repository payload streams"));
        };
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
    const SNAPSHOT_BYTES: usize = STREAM_LIMIT;
    let header = stream_arc_bytes(0).unwrap();
    let allowance = payload_readback_allowance().unwrap();
    assert_eq!(allowance, 2 * STREAM_LIMIT + 2 * header);
    assert_eq!(
        output_bytes(0, STREAM_LIMIT).unwrap(),
        STREAM_LIMIT + 2 * header
    );
    let backing = payload_backing_bytes().unwrap();
    let resources =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(BANK, 2, backing).unwrap())
            .unwrap();
    let baseline = resources.snapshot();
    let mode = RunMode::ContinueExecute;
    // The launch plan can require more headroom than the result retains.
    let control_bytes = super::POST_REAP_CONTROL_BYTES + allowance + SNAPSHOT_BYTES;
    let mut control = resources.reserve(control_bytes, 0, 0).unwrap();
    let pressure = resources
        .reserve(
            BANK - baseline.retained_bytes - control_bytes - QUIET_CAPTURE_BYTES,
            0,
            0,
        )
        .unwrap();
    let extra = resources.reserve(1, 0, 0).unwrap();
    assert!(matches!(
        Captures::new(&resources, mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            requested,
            limit,
            ..
        }) if requested == QUIET_CAPTURE_BYTES as u64 && limit == BANK as u64
    ));
    drop(extra);
    assert_eq!(resources.snapshot().native_fds, baseline.native_fds);
    assert_eq!(resources.snapshot().backing_bytes, baseline.backing_bytes);

    let extra = resources.reserve(0, 0, 1).unwrap();
    assert!(matches!(
        Captures::new(&resources, mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::BackingBytes,
            used: 1,
            requested,
            limit,
        }) if requested == backing && limit == backing
    ));
    drop(extra);
    let extra = resources.reserve(0, 1, 0).unwrap();
    assert!(matches!(
        Captures::new(&resources, mode),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::NativeDescriptors,
            used: 1,
            requested: 2,
            limit: 2,
        })
    ));
    drop(extra);

    let mut captures = Captures::new(&resources, mode).unwrap();
    let admitted = resources.snapshot();
    assert_eq!(admitted.retained_bytes, BANK);
    assert_eq!(admitted.native_fds, 2);
    assert_eq!(admitted.backing_bytes, backing);
    assert_eq!(captures.credit.bytes.charged_bytes(), QUIET_CAPTURE_BYTES);
    for (stderr, byte) in [(false, 0x9e), (true, 0xb7)] {
        for _ in 0..8 {
            captures
                .drain_with(stderr, |buffer| {
                    buffer.fill(byte);
                    buffer[0] = 0;
                    Ok(buffer.len())
                })
                .unwrap();
        }
        captures.drain_with(stderr, |_| Ok(0)).unwrap();
    }

    captures.retire_plan_credit(mode, &mut control, super::POST_REAP_CONTROL_BYTES).unwrap();
    let (stdout, stderr, credit) = captures.read_reaped().unwrap();
    let stdout_ptr = stdout.as_deref().unwrap().as_ptr();
    let stderr_ptr = stderr.as_deref().unwrap().as_ptr();
    assert_eq!(resources.snapshot().retained_bytes, BANK - SNAPSHOT_BYTES);
    assert_eq!(resources.snapshot().native_fds, baseline.native_fds);
    assert_eq!(resources.snapshot().backing_bytes, baseline.backing_bytes);
    assert_eq!(
        control.bytes.charged_bytes(),
        super::POST_REAP_CONTROL_BYTES
    );
    let capture = ReapedCapture {
        stdout,
        stderr,
        code: 7,
        // This test exercises the metered readback. Native tests verify the
        // unforgeable reaped binding and real descendant retirement.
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
        credit,
    };
    let (result, binding, credit) = capture.into_result().unwrap();
    let arc_bytes = 2 * stream_arc_bytes(STREAM_LIMIT).unwrap();
    assert_eq!(
        credit.bytes.charged_bytes(),
        arc_bytes + QUIET_CAPTURE_BYTES
    );
    assert_eq!(result.stdout().as_ptr(), stdout_ptr);
    assert_eq!(result.stderr().as_ptr(), stderr_ptr);
    assert_eq!(result.return_code(), 7);
    assert_eq!(result.stdout().len(), STREAM_LIMIT);
    assert_eq!(result.stderr().len(), STREAM_LIMIT);
    for (bytes, byte) in [(result.stdout(), 0x9e), (result.stderr(), 0xb7)] {
        for chunk in bytes.chunks_exact(8192) {
            assert_eq!(chunk[0], 0);
            assert!(chunk[1..].iter().all(|&actual| actual == byte));
        }
    }

    let snapshot = resources.reserve(SNAPSHOT_BYTES, 0, 0).unwrap();
    assert!(matches!(
        resources.reserve(1, 0, 0),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used, requested: 1, limit,
        }) if used == BANK as u64 && limit == BANK as u64
    ));
    drop((result, binding, credit, snapshot, control, pressure));
    assert_eq!(resources.snapshot().retained_bytes, baseline.retained_bytes);

    let mode = RunMode::FinalizeProjectedArchiveLower;
    let mut control = resources.reserve(super::control_bytes(mode), 0, 0).unwrap();
    let mut captures = Captures::new(&resources, mode).unwrap();
    let initial = resources.snapshot().retained_bytes;
    captures.retire_plan_credit(mode, &mut control, super::POST_REAP_CONTROL_BYTES).unwrap();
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
    assert_eq!(resources.snapshot().retained_bytes, baseline.retained_bytes);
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
