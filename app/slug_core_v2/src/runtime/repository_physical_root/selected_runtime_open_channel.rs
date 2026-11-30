//! One outstanding immutable read on a dedicated, trusted broker channel.
use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::fd::AsRawFd;
use std::os::fd::BorrowedFd;
use std::time::Instant;

use super::MissingOpen;
use super::OpenResult;
use crate::runtime::repository_process_wire as wire;

pub(in crate::runtime) const OPEN_PATH_BYTES: usize = 4096;

pub(in crate::runtime) struct OpenChannel<'a> {
    socket: BorrowedFd<'a>,
    nonce: [u8; 16],
    operation: u64,
    deadline: Instant,
    next: Option<u64>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid selected read exchange")
}

impl<'a> OpenChannel<'a> {
    /// The caller owns the private socket and prepays one reply FD through
    /// consumption. No tracee can inherit either endpoint.
    pub(in crate::runtime) fn new(
        socket: BorrowedFd<'a>,
        nonce: [u8; 16],
        operation: u64,
        deadline: Instant,
    ) -> io::Result<Self> {
        wire::check_socket(socket)?;
        Ok(Self {
            socket,
            nonce,
            operation,
            deadline,
            next: Some(1),
        })
    }

    pub(in crate::runtime) fn request(&mut self, path: &CStr) -> io::Result<OpenResult<File>> {
        let (request, mut reply) = self.begin()?;
        let path = path.to_bytes_with_nul();
        if !path.starts_with(b"/") || path.len() > OPEN_PATH_BYTES {
            return Err(invalid());
        }
        wire::send_body(self.socket, &request, &[], path)?;
        let (received, mut rights, _) =
            self.wait(|| wire::receive_body(self.socket, &mut [], 1))?;
        reply.words[1] = received.words[1];
        if received != reply {
            return Err(invalid());
        }
        let result = match (reply.words[1], rights.len()) {
            (0, 1) => OpenResult::File(rights.pop().unwrap()),
            (error, 0) if error == libc::ENOENT as u64 => OpenResult::Missing(MissingOpen::Entry),
            (error, 0) if error == libc::ENOTDIR as u64 => {
                OpenResult::Missing(MissingOpen::Directory)
            }
            _ => return Err(invalid()),
        };
        self.complete(request);
        Ok(result)
    }

    pub(in crate::runtime) fn serve<T: AsFd>(
        &mut self,
        resolve: impl FnOnce(&CStr) -> io::Result<OpenResult<T>>,
    ) -> io::Result<()> {
        let (request, mut reply) = self.begin()?;
        let mut path = [0u8; OPEN_PATH_BYTES];
        let (received, _, len) = self.wait(|| wire::receive_body(self.socket, &mut path, 0))?;
        if received != request {
            return Err(invalid());
        }
        let path = CStr::from_bytes_with_nul(&path[..len]).map_err(|_| invalid())?;
        if !path.to_bytes().starts_with(b"/") {
            return Err(invalid());
        }
        let resolved = resolve(path)?;
        self.check_deadline()?;
        match resolved {
            OpenResult::File(file) => wire::send(self.socket, &reply, &[file.as_fd()])?,
            OpenResult::Missing(reason) => {
                reply.words[1] = reason.errno() as u64;
                wire::send(self.socket, &reply, &[])?;
            }
        }
        self.complete(request);
        Ok(())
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
                fd: self.socket.as_raw_fd(),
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
        let mut path = [b'x'; OPEN_PATH_BYTES];
        path[0] = b'/';
        path[OPEN_PATH_BYTES - 1] = 0;
        wire::send_body(client.as_fd(), &request, &[], &path).unwrap();
        broker
            .serve::<File>(|received| {
                assert_eq!(received.to_bytes_with_nul(), path);
                Ok(OpenResult::Missing(MissingOpen::Entry))
            })
            .unwrap();
        assert_eq!(wire::receive(client.as_fd()).unwrap().0, reply);
        wire::send_body(client.as_fd(), &request, &[], b"/old\0").unwrap();
        assert!(broker.serve::<File>(|_| unreachable!()).is_err());
        request.words[0] = 2;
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
