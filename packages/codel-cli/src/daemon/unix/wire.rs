//! One length-prefixed request per connection. The client can keep its write
//! half open while it waits for the reply. Only complete requests reach workers.
use super::{Request, IDLE, QUEUE};
use rustix::event::{poll, PollFd, PollFlags};
use std::{
    collections::VecDeque,
    io::{self, ErrorKind, Read},
    os::unix::net::{UnixListener, UnixStream},
    time::{Duration, Instant},
};

const MAX_REQUEST: usize = 4 << 20;
const HEADER: usize = size_of::<u32>();
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(3);

fn too_large() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "daemon arguments exceed 4 MiB")
}

pub(super) fn encode(request: &Request) -> io::Result<Vec<u8>> {
    let mut frame = vec![0; HEADER];
    serde_json::to_writer(&mut frame, request)?;
    let len = frame.len() - HEADER;
    if len > MAX_REQUEST {
        return Err(too_large());
    }
    frame[..HEADER].copy_from_slice(&(len as u32).to_be_bytes());
    Ok(frame)
}

struct Incoming {
    stream: UnixStream,
    bytes: Vec<u8>,
    deadline: Instant,
}

impl Incoming {
    fn new(stream: UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        Ok(Self {
            stream,
            bytes: Vec::new(),
            deadline: Instant::now() + RECEIVE_TIMEOUT,
        })
    }

    fn receive(&mut self) -> io::Result<Option<Request>> {
        let mut buf = [0; 8192];
        loop {
            let remaining = if self.bytes.len() < HEADER {
                HEADER - self.bytes.len()
            } else {
                let len = u32::from_be_bytes(self.bytes[..HEADER].try_into().unwrap()) as usize;
                if len > MAX_REQUEST {
                    return Err(too_large());
                }
                if self.bytes.len() == HEADER + len {
                    return Ok(Some(serde_json::from_slice(&self.bytes[HEADER..])?));
                }
                HEADER + len - self.bytes.len()
            };
            let n = remaining.min(buf.len());
            match self.stream.read(&mut buf[..n]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "incomplete CLI daemon request",
                    ))
                }
                Ok(n) => self.bytes.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if Instant::now() >= self.deadline {
                        return Err(io::Error::new(
                            ErrorKind::TimedOut,
                            "timed out receiving incomplete CLI daemon request before execution",
                        ));
                    }
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// A stalled client must not block other clients or occupy an execution slot.
/// Incomplete requests are bounded independently of the evaluation queue.
pub(super) struct Inbox<'a> {
    listener: &'a UnixListener,
    pending: VecDeque<Incoming>,
}

impl<'a> Inbox<'a> {
    pub(super) fn new(listener: &'a UnixListener) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            pending: VecDeque::new(),
        })
    }

    pub(super) fn next(&mut self) -> io::Result<Option<(UnixStream, io::Result<Request>)>> {
        loop {
            let wait = self.pending.front().map_or(IDLE, |p| {
                p.deadline.saturating_duration_since(Instant::now())
            });
            let mut fds: Vec<_> = self
                .pending
                .iter()
                .map(|p| PollFd::new(&p.stream, PollFlags::IN))
                .collect();
            if self.pending.len() < QUEUE {
                fds.push(PollFd::new(self.listener, PollFlags::IN));
            }
            let timeout = wait.try_into().expect("bounded by the daemon idle timeout");
            match poll(&mut fds, Some(&timeout)) {
                Ok(0) if self.pending.is_empty() => return Ok(None),
                Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => continue,
                Err(e) => return Err(e.into()),
                _ => {}
            }
            let ready = fds.iter().position(|fd| !fd.revents().is_empty());
            drop(fds);
            // Drain readable bytes before deciding that a deadline elapsed.
            // A complete request may already be buffered when we wake up.
            let index = if self
                .pending
                .front()
                .is_some_and(|p| p.deadline <= Instant::now())
            {
                0
            } else if let Some(index) = ready {
                index
            } else {
                continue;
            };
            if let Some(client) = self.pending.get_mut(index) {
                let request = match client.receive() {
                    Ok(None) => continue,
                    Ok(Some(request)) => Ok(request),
                    Err(e) => Err(e),
                };
                let client = self.pending.remove(index).unwrap();
                client.stream.set_nonblocking(false)?;
                return Ok(Some((client.stream, request)));
            }
            match self.listener.accept() {
                Ok((stream, _)) => self.pending.push_back(Incoming::new(stream)?),
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::Interrupted
                            | ErrorKind::WouldBlock
                            | ErrorKind::ConnectionAborted
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::Shutdown};

    #[test]
    fn fragmented_frame_finishes_without_waiting_for_eof() {
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        let mut client = Incoming::new(receiver).unwrap();
        let frame = encode(&Request::Status).unwrap();
        for byte in &frame[..frame.len() - 1] {
            sender.write_all(&[*byte]).unwrap();
            assert!(client.receive().unwrap().is_none());
        }
        sender.write_all(&frame[frame.len() - 1..]).unwrap();
        // Simulate the daemon being descheduled until after its deadline.
        client.deadline = Instant::now();
        assert!(matches!(client.receive(), Ok(Some(Request::Status))));
    }

    #[test]
    fn stalled_connection_does_not_block_another_request() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cli.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let mut inbox = Inbox::new(&listener).unwrap();
        let mut slow = UnixStream::connect(&path).unwrap();
        let mut fast = UnixStream::connect(&path).unwrap();
        let frame = encode(&Request::Reload).unwrap();
        slow.write_all(&frame[..5]).unwrap();
        fast.write_all(&encode(&Request::Status).unwrap()).unwrap();
        let (_, request) = inbox.next().unwrap().unwrap();
        assert!(matches!(request, Ok(Request::Status)));
        slow.write_all(&frame[5..]).unwrap();
        let (_, request) = inbox.next().unwrap().unwrap();
        assert!(matches!(request, Ok(Request::Reload)));
        assert!(inbox.pending.is_empty());
    }

    #[test]
    fn incomplete_requests_never_dispatch_and_receive_a_specific_error() {
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        let mut client = Incoming::new(receiver).unwrap();
        let frame = encode(&Request::Stop).unwrap();
        sender.write_all(&frame[..frame.len() - 1]).unwrap();
        client.deadline = Instant::now();
        assert!(
            matches!(client.receive(), Err(e) if e.kind() == ErrorKind::TimedOut && e.to_string().contains("before execution"))
        );
        sender.shutdown(Shutdown::Write).unwrap();
        assert!(matches!(client.receive(), Err(e) if e.kind() == ErrorKind::UnexpectedEof));
    }

    #[test]
    fn oversized_length_is_rejected_before_reading_the_body() {
        let (mut sender, receiver) = UnixStream::pair().unwrap();
        let mut client = Incoming::new(receiver).unwrap();
        sender.write_all(&u32::MAX.to_be_bytes()).unwrap();
        assert!(matches!(client.receive(), Err(e) if e.kind() == ErrorKind::InvalidData));
        assert_eq!(client.bytes.len(), HEADER);
    }
}
