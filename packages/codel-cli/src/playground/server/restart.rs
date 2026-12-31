//! Re-exec the verified CLI, keeping the loopback listener open throughout.
//! Only a private unlinked file crosses exec with the token and saved runs.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Seek},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    process::Command,
};

#[derive(Serialize, Deserialize)]
struct Handoff {
    token: String,
    snapshot: String,
    runs: Vec<(String, Duration, usize, runner::Run)>,
}

pub(super) fn prepare(server: &Server) -> Result<File> {
    let mut session = server.session.write().unwrap();
    session.prune();
    let mut file = tempfile::tempfile()?;
    let runs: Vec<_> = session
        .runs
        .iter()
        .map(|(id, start, size, run)| (id, start.elapsed(), size, run.as_ref()))
        .collect();
    serde_json::to_writer(
        &mut file,
        &json!({
            "token": server.auth.strip_prefix("Bearer ").context("session")?,
            "snapshot": session.project.snapshot, "runs": runs
        }),
    )?;
    file.rewind()?;
    Ok(file)
}

pub(super) fn resume(fd: i32, session: &mut Session) -> Result<(TcpListener, String)> {
    ensure!(
        fd > 2 && crate::upgrade::edition() == "full",
        "invalid CLI handoff"
    );
    // SAFETY: fcntl validates the inherited descriptor and returns an independent
    // owned descriptor. Never take ownership of a number supplied by the caller.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    ensure!(copy >= 0, "missing Playground listener");
    // SAFETY: copy is a new descriptor owned exclusively by this process.
    let listener = unsafe { TcpListener::from_raw_fd(copy) };
    ensure!(
        listener.local_addr()?.ip() == std::net::Ipv4Addr::LOCALHOST,
        "invalid listener"
    );
    // SAFETY: keep the inherited descriptor private from any subsequent child.
    ensure!(
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
        "listener flags"
    );
    let handoff: Handoff = serde_json::from_reader(io::stdin().take(128 << 20))?;
    // Do not keep saved requests alive or expose the handoff to child processes.
    let null = File::open("/dev/null")?;
    // SAFETY: stdin was reserved for this one handoff and has been fully consumed.
    ensure!(
        unsafe { libc::dup2(null.as_raw_fd(), libc::STDIN_FILENO) } >= 0,
        "reset stdin"
    );
    ensure!(
        handoff.snapshot == session.project.snapshot
            && handoff.token.len() == 64
            && handoff.token.bytes().all(|b| b.is_ascii_hexdigit()),
        "incompatible Playground snapshot"
    );
    ensure!(handoff.runs.len() <= 20, "too many saved runs");
    for (id, age, size, run) in handoff.runs {
        if age < Duration::from_secs(1800)
            && size <= 8 << 20
            && session.project.sets.contains_key(&run.domain)
        {
            session
                .runs
                .push_back((id, Instant::now() - age, size, Arc::new(run)));
        }
    }
    session.prune();
    Ok((listener, handoff.token))
}

fn replacement(exe: &Path, socket: &TcpListener, history: File) -> Result<Command> {
    rustix::io::fcntl_setfd(socket, rustix::io::FdFlags::empty())?;
    let mut cmd = Command::new(exe);
    cmd.args(["playground", "--examples", "--no-open", "--resume-listener"])
        .arg(socket.as_raw_fd().to_string())
        .stdin(history);
    Ok(cmd)
}

// A newer Full release may have a different example snapshot or history format.
// Exercise its real handoff on a private listener before replacing the working CLI.
pub(super) fn check(exe: &Path, mut history: &File) -> Result<()> {
    use std::io::Write;
    let socket = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = socket.local_addr()?;
    let mut child = replacement(exe, &socket, history.try_clone()?)?.spawn()?;
    drop(socket);
    let probe = (|| -> Result<()> {
        let mut stream = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        write!(
            stream,
            "GET / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        )?;
        let mut status = [0; 12];
        stream.read_exact(&mut status)?;
        ensure!(
            &status == b"HTTP/1.1 200",
            "Full did not accept the Playground handoff"
        );
        Ok(())
    })();
    if probe.is_ok() {
        // SAFETY: the child has not been reaped and owns its PID until wait().
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    } else {
        let _ = child.kill();
    }
    child.wait()?;
    history.rewind()?;
    probe.context("Full cannot resume this Playground session")
}

pub(super) fn exec(exe: PathBuf, socket: TcpListener, history: File) -> Result<()> {
    Err(replacement(&exe, &socket, history)?.exec().into())
}
