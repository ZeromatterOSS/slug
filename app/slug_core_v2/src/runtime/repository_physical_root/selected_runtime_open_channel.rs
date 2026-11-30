//! One outstanding immutable path request on the trusted broker channel.
use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::fd::AsRawFd;
use std::task::Poll;
use std::time::Instant;

use super::OpenError;
use super::OpenResult;
use super::PathUse;
use crate::runtime::repository_process_wire as wire;

pub(in crate::runtime) const OPEN_PATH_BYTES: usize = wire::SELECTED_READ_PATH_BYTES;

pub(in crate::runtime) struct OpenChannel<S = File> {
    socket: S,
    nonce: [u8; 16],
    operation: u64,
    deadline: Instant,
    next: Option<u64>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid selected read exchange")
}

impl<S: AsFd> AsFd for OpenChannel<S> {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

impl<S: AsFd> OpenChannel<S> {
    /// The caller owns the private socket and prepays one reply FD through
    /// consumption. No tracee can inherit either endpoint.
    pub(in crate::runtime) fn new(
        socket: S,
        nonce: [u8; 16],
        operation: u64,
        deadline: Instant,
    ) -> io::Result<Self> {
        wire::check_socket(socket.as_fd())?;
        Ok(Self {
            socket,
            nonce,
            operation,
            deadline,
            next: Some(1),
        })
    }

    pub(in crate::runtime) fn request(&mut self, path: &CStr) -> io::Result<OpenResult<File>> {
        self.request_for(path, PathUse::Read)
    }

    pub(in crate::runtime) fn request_metadata(
        &mut self,
        path: &CStr,
    ) -> io::Result<OpenResult<File>> {
        self.request_for(path, PathUse::Metadata)
    }

    pub(in crate::runtime) fn request_executable(
        &mut self,
        path: &CStr,
    ) -> io::Result<OpenResult<File>> {
        self.request_for(path, PathUse::Execute)
    }

    pub(in crate::runtime) fn request_link(&mut self, path: &CStr) -> io::Result<OpenResult<File>> {
        self.request_for(path, PathUse::ReadLink)
    }

    fn request_for(&mut self, path: &CStr, purpose: PathUse) -> io::Result<OpenResult<File>> {
        let (mut request, mut reply) = self.begin()?;
        request.words[1] = purpose as u64;
        reply.words[2] = purpose as u64;
        let path = path.to_bytes_with_nul();
        if !path.starts_with(b"/") || path.len() > OPEN_PATH_BYTES {
            return Err(invalid());
        }
        wire::send_body(self.as_fd(), &request, &[], path)?;
        let (received, mut rights, _) =
            self.wait(|| wire::receive_body(self.as_fd(), &mut [], 1))?;
        reply.words[1] = received.words[1];
        if received != reply {
            return Err(invalid());
        }
        let result = match (reply.words[1], rights.len()) {
            (0, 1) => OpenResult::File(rights.pop().unwrap()),
            (error, 0) if error == libc::ENOENT as u64 => OpenResult::Error(OpenError::NoEntry),
            (error, 0) if error == libc::ENOTDIR as u64 => {
                OpenResult::Error(OpenError::NotDirectory)
            }
            (error, 0) if purpose == PathUse::ReadLink && error == libc::EINVAL as u64 => {
                OpenResult::Error(OpenError::NotSymlink)
            }
            _ => return Err(invalid()),
        };
        self.complete(request);
        Ok(result)
    }

    #[cfg(test)]
    pub(in crate::runtime) fn serve<T: AsFd>(
        &mut self,
        resolve: impl FnOnce(&CStr) -> io::Result<OpenResult<T>>,
    ) -> io::Result<()> {
        match self.service(true, |path, purpose| {
            if purpose != PathUse::Read {
                return Err(invalid());
            }
            resolve(path)
        })? {
            Poll::Ready(()) => Ok(()),
            Poll::Pending => Err(invalid()),
        }
    }

    pub(in crate::runtime) fn try_serve<T: AsFd>(
        &mut self,
        resolve: impl FnOnce(&CStr, PathUse) -> io::Result<OpenResult<T>>,
    ) -> io::Result<Poll<()>> {
        self.service(false, resolve)
    }

    fn service<T: AsFd>(
        &mut self,
        wait: bool,
        resolve: impl FnOnce(&CStr, PathUse) -> io::Result<OpenResult<T>>,
    ) -> io::Result<Poll<()>> {
        let (mut request, mut reply) = self.begin()?;
        let mut path = [0u8; OPEN_PATH_BYTES];
        let mut receive = || wire::receive_body(self.as_fd(), &mut path, 0);
        let (received, _, len) = match if wait { self.wait(receive) } else { receive() } {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                self.next = Some(request.words[0]);
                return Ok(Poll::Pending);
            }
            result => result?,
        };
        let purpose = match received.words[1] {
            0 => PathUse::Read,
            1 => PathUse::Metadata,
            2 => PathUse::Execute,
            3 => PathUse::ReadLink,
            _ => return Err(invalid()),
        };
        request.words[1] = purpose as u64;
        reply.words[2] = purpose as u64;
        if received != request {
            return Err(invalid());
        }
        let path = CStr::from_bytes_with_nul(&path[..len]).map_err(|_| invalid())?;
        if !path.to_bytes().starts_with(b"/") {
            return Err(invalid());
        }
        let resolved = resolve(path, purpose)?;
        self.check_deadline()?;
        match resolved {
            OpenResult::File(file) => wire::send(self.as_fd(), &reply, &[file.as_fd()])?,
            OpenResult::Error(reason) => {
                reply.words[1] = reason.errno() as u64;
                wire::send(self.as_fd(), &reply, &[])?;
            }
        }
        self.complete(request);
        Ok(Poll::Ready(()))
    }

    fn begin(&mut self) -> io::Result<(wire::Frame, wire::Frame)> {
        let seq = self.next.take().ok_or_else(invalid)?;
        self.check_deadline()?;
        let mut request = wire::Frame::new(wire::Kind::SelectedRead, self.nonce, self.operation);
        request.words[0] = seq;
        let reply = wire::Frame {
            kind: wire::Kind::SelectedReadReply,
            ..request
        };
        Ok((request, reply))
    }

    fn complete(&mut self, request: wire::Frame) {
        self.next = request.words[0].checked_add(1);
    }

    fn check_deadline(&self) -> io::Result<()> {
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    fn wait<T>(&self, mut receive: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        loop {
            self.check_deadline()?;
            match receive() {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
            let mut ready = libc::pollfd {
                fd: self.as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut ready, 1, 10) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use nix::sys::socket::AddressFamily;
    use nix::sys::socket::SockFlag;
    use nix::sys::socket::SockType;
    use nix::sys::socket::socketpair;

    use super::*;

    #[test]
    fn selected_read_channel_enforces_packet_and_reply_ownership() {
        let (client, server) = socketpair(
            AddressFamily::Unix,
            SockType::SeqPacket,
            None,
            SockFlag::SOCK_CLOEXEC,
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let nonce = [1; 16];
        let operation = 17;
        let open = File::open("/dev/null").unwrap();
        let mut request = wire::Frame::new(wire::Kind::SelectedRead, nonce, operation);
        request.words[0] = 1;
        let mut reply = wire::Frame {
            kind: wire::Kind::SelectedReadReply,
            ..request
        };
        reply.words[1] = libc::ENOENT as u64;

        let mut broker = OpenChannel::new(server.as_fd(), nonce, operation, deadline).unwrap();
        assert!(
            broker
                .try_serve::<File>(|_, _| unreachable!())
                .unwrap()
                .is_pending()
        );
        let mut path = [b'x'; OPEN_PATH_BYTES];
        path[0] = b'/';
        path[OPEN_PATH_BYTES - 1] = 0;
        wire::send_body(client.as_fd(), &request, &[], &path).unwrap();
        assert!(
            broker
                .try_serve::<File>(|received, purpose| {
                    assert!(purpose == PathUse::Read);
                    assert_eq!(received.to_bytes_with_nul(), path);
                    Ok(OpenResult::Error(OpenError::NoEntry))
                })
                .unwrap()
                .is_ready()
        );
        assert_eq!(wire::receive(client.as_fd()).unwrap().0, reply);
        let mut metadata = request;
        metadata.words[0] = 2;
        metadata.words[1] = PathUse::Metadata as u64;
        wire::send_body(client.as_fd(), &metadata, &[], b"/directory\0").unwrap();
        assert!(
            broker
                .try_serve::<File>(|path, purpose| {
                    assert_eq!(path, c"/directory");
                    assert!(purpose == PathUse::Metadata);
                    Ok(OpenResult::Error(OpenError::NoEntry))
                })
                .unwrap()
                .is_ready()
        );
        let mut metadata_reply = reply;
        metadata_reply.words[0] = 2;
        metadata_reply.words[2] = PathUse::Metadata as u64;
        assert_eq!(wire::receive(client.as_fd()).unwrap().0, metadata_reply);
        wire::send_body(client.as_fd(), &request, &[], b"/old\0").unwrap();
        assert!(broker.serve::<File>(|_| unreachable!()).is_err());
        request.words[0] = 3;
        wire::send_body(client.as_fd(), &request, &[], b"/new\0").unwrap();
        assert!(broker.serve::<File>(|_| unreachable!()).is_err());
        assert_eq!(
            wire::receive_body(server.as_fd(), &mut path, 0).unwrap().0,
            request
        );

        request.words[0] = 1;
        wire::send_body(client.as_fd(), &request, &[open.as_fd()], b"/fd\0").unwrap();
        let mut broker = OpenChannel::new(server.as_fd(), nonce, operation, deadline).unwrap();
        assert!(broker.serve::<File>(|_| unreachable!()).is_err());
        wire::send(server.as_fd(), &reply, &[open.as_fd()]).unwrap();
        let mut broker = OpenChannel::new(client.as_fd(), nonce, operation, deadline).unwrap();
        assert!(broker.request(c"/file").is_err());
        assert!(broker.request(c"/file").is_err());
        assert_eq!(
            wire::receive_body(server.as_fd(), &mut path, 0).unwrap().0,
            request
        );
        assert_eq!(
            wire::receive_body(server.as_fd(), &mut path, 0)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock,
        );
    }
}
