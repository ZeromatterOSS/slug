//! The process worker owns interpreter requests until native attachment ends.
use super::super::mount_lease::selected_runtime_volume::OpenChannel;
use super::*;

pub(super) struct InterpreterBroker {
    channel: OpenChannel,
    served: usize,
    _credit: resources::ResourceCredit,
}

impl InterpreterBroker {
    pub(super) fn start(
        owner: &impl ProcessLaunch,
        control: BorrowedFd<'_>,
        successor: &Frame,
    ) -> Result<Option<Self>, PhysicalRootError> {
        if owner.selected_interpreters().is_empty() {
            return Ok(None);
        }
        if owner.mode() != RunMode::AttachSelectedWorkspace {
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
            _credit: credit,
        }))
    }

    pub(super) fn service(
        &mut self,
        owner: &impl ProcessLaunch,
        stop: &AtomicBool,
    ) -> Result<(), PhysicalRootError> {
        let Some(expected) = owner.selected_interpreters().get(self.served) else {
            return Ok(());
        };
        let ready = self.channel.try_serve(|path| {
            if path != expected.as_c_str() {
                return Err(invalid("unexpected selected interpreter spelling"));
            }
            match owner.selected_read(path, &|| !stop.load(Ordering::Acquire)) {
                Ok(OpenResult::File(file)) => Ok(OpenResult::File(file)),
                Err(PhysicalRootError::Io(error)) => Err(error),
                _ => Err(invalid("selected interpreter lacks a sealed executable")),
            }
        })?;
        if ready.is_ready() {
            self.served += 1;
        }
        Ok(())
    }

    pub(super) fn pending_fd(&self, count: usize) -> i32 {
        if self.served < count {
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
