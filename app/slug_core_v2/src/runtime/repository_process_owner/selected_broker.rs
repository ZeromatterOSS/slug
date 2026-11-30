//! The worker owns immutable runtime reads until the selected helper is reaped.
use super::super::mount_lease::selected_runtime_volume::OpenChannel;
use super::*;

pub(super) struct SelectedBroker {
    channel: OpenChannel,
    served: usize,
    payload: bool,
    closed: bool,
    _credit: resources::ResourceCredit,
}

impl SelectedBroker {
    pub(super) fn start(
        owner: &impl ProcessLaunch,
        control: BorrowedFd<'_>,
        successor: &Frame,
    ) -> Result<Option<Self>, PhysicalRootError> {
        let payload = owner.mode() == RunMode::ExecuteSelectedWorkspace;
        if owner.selected_interpreters().is_empty() && !payload {
            return Ok(None);
        }
        if !owner.mode().selected_workspace() {
            return Err(PhysicalRootError::Mode);
        }
        let credit = owner.resources().reserve(
            wire::SELECTED_READ_PATH_BYTES + std::mem::size_of::<Self>(),
            3,
            0,
        )?;
        let (local, remote) = spawn::socket()?;
        let channel = OpenChannel::new(
            local,
            successor.nonce,
            successor.index,
            owner.scope().work_deadline(),
        )?;
        let frame = Frame::new(Kind::SelectedBroker, successor.nonce, successor.index);
        wire::send(control, &frame, &[remote.as_fd()])?;
        Ok(Some(Self {
            channel,
            served: 0,
            payload,
            closed: false,
            _credit: credit,
        }))
    }

    pub(super) fn service(
        &mut self,
        owner: &impl ProcessLaunch,
        stop: &AtomicBool,
    ) -> Result<(), PhysicalRootError> {
        let expected = owner.selected_interpreters().get(self.served);
        if self.closed || (expected.is_none() && !self.payload) {
            return Ok(());
        }
        let ready = self.channel.try_serve(|path, purpose| {
            if expected
                .is_some_and(|expected| path != expected.as_c_str() || purpose != PathUse::Read)
            {
                return Err(invalid("unexpected selected interpreter spelling"));
            }
            match owner.selected_read(path, purpose, &|| !stop.load(Ordering::Acquire)) {
                Ok(OpenResult::File(file)) => Ok(OpenResult::File(file)),
                Ok(OpenResult::Error(reason)) if expected.is_none() => {
                    Ok(OpenResult::Error(reason))
                }
                Err(PhysicalRootError::Io(error)) => Err(error),
                _ if expected.is_some() => {
                    Err(invalid("selected interpreter lacks a sealed executable"))
                }
                _ if purpose == PathUse::Metadata => {
                    Err(invalid("selected runtime path lacks certified metadata"))
                }
                _ if purpose == PathUse::Execute => {
                    Err(invalid("selected descendant lacks a certified executable"))
                }
                _ if purpose == PathUse::ReadLink => Err(invalid(
                    "selected runtime path lacks a certified link lookup",
                )),
                _ => Err(invalid("selected runtime path lacks a certified read")),
            }
        });
        match ready {
            Ok(std::task::Poll::Ready(())) if expected.is_some() => self.served += 1,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof && expected.is_none() => {
                self.closed = true;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub(super) fn pending_fd(&self, count: usize) -> i32 {
        if !self.closed && (self.served < count || self.payload) {
            self.channel.as_fd().as_raw_fd()
        } else {
            -1
        }
    }

    pub(super) fn check_done(&self, count: usize) -> io::Result<()> {
        if self.served != count || !eof(self.channel.as_fd())? {
            return Err(invalid("selected interpreter channel was not exhausted"));
        }
        Ok(())
    }
}
