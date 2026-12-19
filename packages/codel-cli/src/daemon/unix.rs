use super::{cache::Cache, Action, Reply};
use crate::{json, Cli, Path, PathBuf, Report};
use clap::Parser;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, ErrorKind, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    process::{Command, Stdio},
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

mod wire;

const WORKERS: usize = 8;
const IDLE: Duration = Duration::from_secs(900);
const QUEUE: usize = 64;

#[derive(Serialize, Deserialize)]
enum Request {
    Status,
    Stop,
    Reload,
    Run { cwd: PathBuf, args: Vec<OsString> },
}

// Keep names short enough for macOS sockaddr_un even with a deep workspace.
// A CLI rebuild, different runtime home or changed provider environment must
// never accidentally reuse a process with another connector configuration.
fn socket(home: Option<PathBuf>) -> io::Result<PathBuf> {
    // SAFETY: geteuid has no arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = PathBuf::from(format!("/tmp/codel-{uid}"));
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(io::Error::other("unsafe daemon directory"));
    }
    let binary = env::current_exe()?.metadata()?;
    let mut hash = Sha256::new();
    hash.update(format!(
        "v2:{}:{}:{}:{}",
        binary.dev(),
        binary.ino(),
        binary.mtime(),
        binary.mtime_nsec()
    ));
    if let Ok(home) = codel::RuntimeHome::resolve(home) {
        hash.update(
            std::path::absolute(home.root())?
                .as_os_str()
                .as_encoded_bytes(),
        );
    }
    let mut vars: Vec<_> = env::vars_os().collect();
    vars.sort();
    for (name, value) in vars {
        if [
            "PWD",
            "OLDPWD",
            "_",
            "SHLVL",
            "CODEL_NO_DAEMON",
            "CODEX_TOOL_CALL_ID",
        ]
        .iter()
        .any(|s| name == *s)
        {
            continue;
        }
        hash.update([0]);
        hash.update(name.as_encoded_bytes());
        hash.update(b"=");
        hash.update(value.as_encoded_bytes());
    }
    let key = format!("{:x}", hash.finalize());
    Ok(dir.join(format!("{}.sock", &key[..32])))
}

fn connect(path: &Path) -> io::Result<Option<UnixStream>> {
    // A transient connect failure is safe to retry only before sending data.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => return Ok(Some(stream)),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                return Ok(None)
            }
            Err(e)
                if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock)
                    && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("connecting to CLI daemon: {e}"),
                ))
            }
        }
    }
}

fn lock_file(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

fn start(path: &Path, home: Option<PathBuf>) -> io::Result<UnixStream> {
    // Concurrent first calls elect a single starter before spawning.
    let starter = lock_file(&path.with_file_name("startup.lock"))?;
    starter.lock()?;
    if let Some(stream) = connect(path)? {
        return Ok(stream);
    }
    let mut cmd = Command::new(env::current_exe()?);
    if let Some(home) = home {
        cmd.arg("--home").arg(std::path::absolute(home)?);
    }
    let mut child = cmd
        .args(["daemon", "serve"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(stream) = connect(path)? {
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

fn exchange(home: Option<PathBuf>, message: Request, auto_start: bool) -> io::Result<Reply> {
    let request = wire::encode(&message)?;
    let path = socket(home.clone())?;
    let mut stream = match connect(&path)? {
        Some(stream) => stream,
        None if auto_start => start(&path, home)?,
        None if matches!(message, Request::Status | Request::Stop) => {
            return Ok(Reply::from_result(Ok(json!({"running":false}))));
        }
        None => return Err(io::Error::other("daemon is not running")),
    };
    // Never retry after sending: a failed read cannot tell us whether the
    // requested evaluation already made a state change.
    stream
        .write_all(&request)
        .map_err(|e| io::Error::new(e.kind(), format!("sending CLI daemon request: {e}")))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|e| reply_error(e.kind(), e))?;
    serde_json::from_slice(&response).map_err(|e| reply_error(ErrorKind::InvalidData, e))
}

fn reply_error(kind: ErrorKind, error: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        kind,
        format!("failed to read CLI daemon reply (execution outcome unknown): {error}"),
    )
}

pub fn request(home: Option<PathBuf>) -> Reply {
    let result = env::current_dir().and_then(|cwd| {
        exchange(
            home,
            Request::Run {
                cwd,
                args: env::args_os().collect(),
            },
            true,
        )
    });
    result.unwrap_or_else(|e| Reply::from_result(Err(e.into())))
}

pub fn control(action: Action, home: Option<PathBuf>) -> Reply {
    let message = match action {
        Action::Serve => return Reply::from_result(serve(home)),
        Action::Start | Action::Status => Request::Status,
        Action::Reload => Request::Reload,
        Action::Stop => Request::Stop,
    };
    exchange(home, message, matches!(action, Action::Start))
        .unwrap_or_else(|e| Reply::from_result(Err(e.into())))
}

fn send(mut stream: UnixStream, result: Report) {
    let reply = Reply::from_result(result);
    if let Ok(bytes) = serde_json::to_vec(&reply) {
        let _ = stream.write_all(&bytes);
    }
}

fn serve(home: Option<PathBuf>) -> Report {
    let path = socket(home)?;
    let owner = lock_file(&path.with_extension("lock"))?;
    owner.try_lock()?;
    // Only the lock holder can reclaim the socket left by a crashed process.
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket())
    {
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    let cache = Cache::default();
    let (jobs, queue) = mpsc::sync_channel::<(UnixStream, Cli, PathBuf)>(QUEUE);
    let queue = Mutex::new(queue);
    let (shutdown, stop) = mpsc::channel::<()>();
    let mut stopping = None;
    let result = thread::scope(|scope| -> io::Result<()> {
        let cache = &cache;
        scope.spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                stop.recv_timeout(Duration::from_secs(2))
            {
                cache.poll();
            }
        });
        for _ in 0..WORKERS {
            scope.spawn(|| loop {
                let job = queue.lock().unwrap().recv();
                let Ok((stream, cli, cwd)) = job else { break };
                send(stream, cache.run(cli, &cwd));
            });
        }
        let result = accept(&listener, cache, &jobs, &mut stopping);
        drop(listener);
        drop(jobs);
        drop(shutdown);
        result
    });
    fs::remove_file(&path)?;
    fs::remove_file(path.with_extension("lock"))?;
    drop(owner);
    result?;
    if let Some(stream) = stopping {
        send(stream, Ok(json!({"running":false})));
    }
    Ok(json!({"running":false}))
}

fn accept(
    listener: &UnixListener,
    cache: &Cache,
    jobs: &mpsc::SyncSender<(UnixStream, Cli, PathBuf)>,
    stopping: &mut Option<UnixStream>,
) -> io::Result<()> {
    let mut inbox = wire::Inbox::new(listener)?;
    while let Some((stream, request)) = inbox.next()? {
        match request {
            Err(e) => send(stream, Err(e.into())),
            Ok(Request::Stop) => {
                *stopping = Some(stream);
                break;
            }
            Ok(Request::Status) => send(stream, cache.status(false)),
            Ok(Request::Reload) => send(stream, cache.status(true)),
            Ok(Request::Run { cwd, args }) => match Cli::try_parse_from(args) {
                Err(e) => send(stream, Err(e.into())),
                Ok(cli) => {
                    if let Err(err) = jobs.try_send((stream, cli, cwd)) {
                        let (stream, _, _) = match err {
                            mpsc::TrySendError::Full(job)
                            | mpsc::TrySendError::Disconnected(job) => job,
                        };
                        send(
                            stream,
                            Err(codel::err("E_HOST_BUSY", "daemon queue full").into()),
                        );
                    }
                }
            },
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lost_reply_does_not_resubmit_a_run() {
        let root = tempfile::tempdir().unwrap();
        let home = Some(root.path().to_owned());
        let path = socket(home.clone()).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let mut inbox = wire::Inbox::new(&listener).unwrap();
        let (tx, rx) = mpsc::channel();
        let caller = thread::spawn(move || {
            let run = Request::Run {
                cwd: PathBuf::from("/"),
                args: vec!["codel".into(), "execute".into()],
            };
            let _ = tx.send(exchange(home, run, true).err());
        });
        let (stream, request) = inbox.next().unwrap().unwrap();
        assert!(matches!(request, Ok(Request::Run { .. })));
        // Simulate a worker that committed State but lost the connection.
        drop(stream);
        let result = rx.recv_timeout(Duration::from_secs(5));
        let next = listener.accept();
        fs::remove_file(path).unwrap();
        assert!(matches!(next, Err(e) if e.kind() == ErrorKind::WouldBlock));
        let error = result.unwrap().unwrap();
        assert!(error.to_string().contains("execution outcome unknown"));
        caller.join().unwrap();
    }
}
