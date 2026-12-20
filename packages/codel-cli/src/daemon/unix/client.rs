//! A single monotonic deadline covers connect, startup and every read and write.
//! Interrupted syscalls never reset the budget. Only connect may be retried.
use super::*;
use rustix::{
    event::{poll, PollFd, PollFlags},
    io::{fcntl_setfd, Errno, FdFlags},
    net::{self, AddressFamily, SocketAddrUnix, SocketType},
};

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let wait = deadline.saturating_duration_since(Instant::now());
    if wait.is_zero() {
        Err(io::Error::new(
            ErrorKind::TimedOut,
            "CLI daemon deadline exceeded",
        ))
    } else {
        Ok(wait)
    }
}

fn ready(socket: &UnixStream, flags: PollFlags, deadline: Instant) -> io::Result<()> {
    loop {
        let timeout = remaining(deadline)?.try_into().expect("bounded deadline");
        match poll(&mut [PollFd::new(socket, flags)], Some(&timeout)) {
            Ok(0) | Err(Errno::INTR | Errno::AGAIN) => continue,
            Ok(_) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
}

fn connect(path: &Path, deadline: Instant) -> io::Result<Option<UnixStream>> {
    let addr = SocketAddrUnix::new(path)?;
    loop {
        remaining(deadline)?;
        // A full Unix listen backlog can block even the first connect.
        let socket = net::socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
        fcntl_setfd(&socket, FdFlags::CLOEXEC)?;
        let socket = UnixStream::from(socket);
        socket.set_nonblocking(true)?;
        match net::connect(&socket, &addr) {
            Ok(()) => return Ok(Some(socket)),
            Err(Errno::INPROGRESS) => {
                ready(&socket, PollFlags::OUT, deadline)?;
                if let Some(e) = socket.take_error()? {
                    return Err(e);
                }
                return Ok(Some(socket));
            }
            Err(Errno::NOENT | Errno::CONNREFUSED) => return Ok(None),
            Err(Errno::INTR | Errno::AGAIN) => thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.into()),
        }
    }
}

// A launcher may pass extra descriptors (including pipes belonging to a
// concurrent invocation). Keeping even one writer open in the server prevents
// that invocation from ever seeing EOF. Mark them in the short-lived CLI
// before spawning, leaving stdio and the spawn implementation's own FDs alone.
fn isolate_daemon_fds(deadline: Instant) -> io::Result<()> {
    fn mark(fd: libc::c_int) -> io::Result<()> {
        if fd > 2 {
            // SAFETY: F_SETFD only changes the descriptor flag in this process.
            // A descriptor that has disappeared is already safe to ignore.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::EBADF) {
                    return Err(e);
                }
            }
        }
        Ok(())
    }
    if let Ok(entries) = fs::read_dir("/proc/self/fd").or_else(|_| fs::read_dir("/dev/fd")) {
        for entry in entries {
            remaining(deadline)?;
            if let Ok(fd) = entry?.file_name().to_string_lossy().parse() {
                mark(fd)?;
            }
        }
    } else {
        // Unix without a mounted descriptor directory.
        // SAFETY: sysconf takes no pointers.
        let max = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        let limit = i32::try_from(max)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| io::Error::other("cannot determine open file limit"))?;
        for fd in 3..limit {
            if fd % 1024 == 0 {
                remaining(deadline)?;
            }
            mark(fd)?;
        }
    }
    Ok(())
}

fn start(path: &Path, home: Option<PathBuf>, deadline: Instant) -> io::Result<UnixStream> {
    let starter = lock_file(&path.with_file_name("startup.lock"))?;
    loop {
        remaining(deadline)?;
        match starter.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    if let Some(stream) = connect(path, deadline)? {
        return Ok(stream);
    }
    let mut cmd = Command::new(env::current_exe()?);
    if let Some(home) = home {
        cmd.arg("--home").arg(std::path::absolute(home)?);
    }
    isolate_daemon_fds(deadline)?;
    remaining(deadline)?;
    let mut child = cmd
        .args(["daemon", "serve"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    while Instant::now() < deadline {
        if let Some(stream) = connect(path, deadline)? {
            return Ok(stream);
        }
        if child.try_wait()?.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    Err(io::Error::other(
        "daemon startup failed, use --no-daemon to run locally",
    ))
}

pub(super) fn write(
    mut stream: &UnixStream,
    mut bytes: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    while !bytes.is_empty() {
        remaining(deadline)?;
        match stream.write(bytes) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => ready(stream, PollFlags::OUT, deadline)?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read(mut stream: &UnixStream, deadline: Instant) -> io::Result<Reply> {
    let mut bytes = Vec::new();
    let mut buf = [0; 16384];
    loop {
        remaining(deadline)?;
        match stream.read(&mut buf) {
            Ok(0) => return Ok(serde_json::from_slice(&bytes)?),
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => ready(stream, PollFlags::IN, deadline)?,
            Err(e) => return Err(e),
        }
    }
}

pub(super) fn exchange(
    home: Option<PathBuf>,
    message: Request,
    auto_start: bool,
) -> io::Result<Reply> {
    let now = Instant::now();
    let deadline = now + TIMEOUT;
    let startup = now + Duration::from_secs(5);
    let request = wire::encode(&message)?;
    let path = socket(home.clone())?;
    let stream = match connect(&path, startup)? {
        Some(stream) => stream,
        None if auto_start => start(&path, home, startup)?,
        None if matches!(message, Request::Status | Request::Stop) => {
            return Ok(Reply::from_result(Ok(json!({"running":false}))));
        }
        None => return Err(io::Error::other("daemon is not running")),
    };
    write(&stream, &request, deadline)
        .map_err(|e| io::Error::new(e.kind(), format!("sending CLI daemon request: {e}")))?;
    // Once the full frame has been sent a State commit might have happened.
    read(&stream, deadline).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("failed to read CLI daemon reply (execution outcome unknown): {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_covers_stalled_senders_and_partial_replies() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        client.set_nonblocking(true).unwrap();
        peer.write_all(b"{").unwrap();
        let deadline = || Instant::now() + Duration::from_millis(40);
        assert!(matches!(read(&client,deadline()),Err(e) if e.kind()==ErrorKind::TimedOut));
        assert!(
            matches!(write(&client,&vec![0;8<<20],deadline()),Err(e) if e.kind()==ErrorKind::TimedOut)
        );
    }
}
