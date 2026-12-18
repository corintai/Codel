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
    net::Shutdown,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    process::{Command, Stdio},
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

const WORKERS: usize = 8;
const IDLE: Duration = Duration::from_secs(900);
const MAX_REQUEST: u64 = 4 << 20;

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
        "v1:{}:{}:{}:{}",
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
    match UnixStream::connect(path) {
        Ok(stream) => Ok(Some(stream)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            Ok(None)
        }
        Err(e) => Err(e),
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
    let request = serde_json::to_vec(&message)?;
    if request.len() as u64 > MAX_REQUEST {
        return Err(io::Error::other("daemon arguments exceed 4 MiB"));
    }
    stream.write_all(&request)?;
    stream.shutdown(Shutdown::Write)?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    Ok(serde_json::from_slice(&response)?)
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

fn read_message(stream: &UnixStream) -> io::Result<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut bytes = Vec::new();
    stream.take(MAX_REQUEST + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_REQUEST {
        return Err(io::Error::other("daemon request too large"));
    }
    Ok(serde_json::from_slice(&bytes)?)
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
    let (jobs, queue) = mpsc::sync_channel::<(UnixStream, Cli, PathBuf)>(64);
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
    let mut poll = libc::pollfd {
        fd: listener.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: the descriptor is borrowed from the live listener and poll
        // points to exactly one initialized, writable pollfd.
        match unsafe { libc::poll(&mut poll, 1, IDLE.as_millis() as i32) } {
            0 => break,
            -1 if io::Error::last_os_error().kind() == ErrorKind::Interrupted => continue,
            -1 => return Err(io::Error::last_os_error()),
            _ => {}
        }
        let (stream, _) = listener.accept()?;
        match read_message(&stream) {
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
