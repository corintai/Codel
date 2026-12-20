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
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

mod client;
mod wire;
use client::exchange;
const TIMEOUT: Duration = Duration::from_secs(60);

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
        "v3:{}:{}:{}:{}",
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

fn lock_file(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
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

#[derive(Default)]
struct Stats {
    queued: AtomicUsize,
    active: AtomicUsize,
    completed: AtomicUsize,
    errors: AtomicUsize,
    rejected: AtomicUsize,
    expired: AtomicUsize,
    reply_failures: AtomicUsize,
}

impl Stats {
    fn status(&self, cache: &Cache) -> Report {
        let mut status = cache.status(false)?;
        status["workers"] = json!(WORKERS);
        status["queue_capacity"] = json!(QUEUE);
        status["active"] = json!(self.active.load(Relaxed));
        status["queued"] = json!(self.queued.load(Relaxed));
        status["completed"] = json!(self.completed.load(Relaxed));
        status["errors"] = json!(self.errors.load(Relaxed));
        status["rejected"] = json!(self.rejected.load(Relaxed));
        status["expired"] = json!(self.expired.load(Relaxed));
        status["reply_failures"] = json!(self.reply_failures.load(Relaxed));
        Ok(status)
    }
    fn send(&self, stream: &UnixStream, result: Report, budget: Duration) {
        let reply = Reply::from_result(result);
        let send = || -> io::Result<()> {
            stream.set_nonblocking(true)?;
            client::write(
                stream,
                &serde_json::to_vec(&reply)?,
                Instant::now() + budget,
            )
        };
        if send().is_err() {
            self.reply_failures.fetch_add(1, Relaxed);
        }
    }
}

struct Job {
    stream: UnixStream,
    request: Request,
    queued_at: Instant,
}

impl Job {
    fn run(self, cache: &Cache, stats: &Stats) {
        stats.queued.fetch_sub(1, Relaxed);
        stats.active.fetch_add(1, Relaxed);
        let result = if self.queued_at.elapsed() >= TIMEOUT {
            stats.expired.fetch_add(1, Relaxed);
            Err(codel::err(
                "E_TIMEOUT",
                "daemon queue deadline exceeded before execution",
            )
            .into())
        } else {
            match self.request {
                Request::Reload => cache.status(true),
                Request::Run { cwd, args } => match Cli::try_parse_from(args) {
                    Ok(cli) => cache.run(cli, &cwd),
                    Err(e) => Err(e.into()),
                },
                _ => unreachable!("control message on worker queue"),
            }
        };
        if result.is_err() {
            stats.errors.fetch_add(1, Relaxed);
        }
        stats.completed.fetch_add(1, Relaxed);
        stats.send(&self.stream, result, Duration::from_secs(30));
        stats.active.fetch_sub(1, Relaxed);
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
    let stats = Stats::default();
    let (jobs, queue) = mpsc::sync_channel::<Job>(QUEUE);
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
                let Ok(job) = job else { break };
                job.run(cache, &stats);
            });
        }
        let result = accept(&listener, cache, &jobs, &mut stopping, &stats);
        drop(listener);
        drop(jobs);
        drop(shutdown);
        result
    });
    fs::remove_file(&path)?;
    // Keep the lock inode stable. A waiter may already have opened this
    // file while workers were draining after the listener closed.
    drop(owner);
    result?;
    if let Some(stream) = stopping {
        stats.send(
            &stream,
            Ok(json!({"running":false})),
            Duration::from_secs(1),
        );
    }
    Ok(json!({"running":false}))
}

fn accept(
    listener: &UnixListener,
    cache: &Cache,
    jobs: &mpsc::SyncSender<Job>,
    stopping: &mut Option<UnixStream>,
    stats: &Stats,
) -> io::Result<()> {
    let mut inbox = wire::Inbox::new(listener)?;
    while let Some((stream, request)) = inbox.next()? {
        let short = Duration::from_millis(100);
        match request {
            Err(e) => {
                if e.kind() == ErrorKind::TimedOut {
                    stats.expired.fetch_add(1, Relaxed);
                }
                stats.send(&stream, Err(e.into()), short);
            }
            Ok(Request::Stop) => {
                *stopping = Some(stream);
                break;
            }
            Ok(Request::Status) => stats.send(&stream, stats.status(cache), short),
            Ok(request) => {
                stats.queued.fetch_add(1, Relaxed);
                if let Err(err) = jobs.try_send(Job {
                    stream,
                    request,
                    queued_at: Instant::now(),
                }) {
                    stats.queued.fetch_sub(1, Relaxed);
                    stats.rejected.fetch_add(1, Relaxed);
                    let (mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) =
                        err;
                    stats.send(
                        &job.stream,
                        Err(codel::err("E_HOST_BUSY", "daemon queue full").into()),
                        short,
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_queued_jobs_expire_before_dispatch() {
        let cache = Cache::default();
        let stats = Stats::default();
        let (stream, mut peer) = UnixStream::pair().unwrap();
        stats.queued.fetch_add(1, Relaxed);
        Job {
            stream,
            request: Request::Reload,
            queued_at: Instant::now() - TIMEOUT,
        }
        .run(&cache, &stats);
        let reply: Reply = serde_json::from_reader(&mut peer).unwrap();
        assert!(!reply.ok);
        assert_eq!(reply.value["code"], "E_TIMEOUT");
        let status = stats.status(&cache).unwrap();
        assert_eq!(status["expired"], 1);
        assert_eq!(status["completed"], 1);
        assert_eq!(status["errors"], 1);
        assert_eq!(status["active"], 0);
        assert_eq!(status["queued"], 0);
    }

    #[test]
    fn full_queue_rejects_work_but_serves_status() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("test.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let (jobs, _waiting) = mpsc::sync_channel::<Job>(0);
        let stats = Stats::default();
        let cache = Cache::default();
        thread::scope(|scope| {
            scope.spawn(|| {
                let mut stop = None;
                accept(&listener, &cache, &jobs, &mut stop, &stats).unwrap();
                stats.send(
                    &stop.unwrap(),
                    Ok(json!({"running":false})),
                    Duration::from_secs(1),
                );
            });
            let request = |request| {
                let mut peer = UnixStream::connect(&path).unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                peer.write_all(&wire::encode(&request).unwrap()).unwrap();
                serde_json::from_reader::<_, Reply>(peer).unwrap()
            };
            let rejected = request(Request::Reload);
            let status = request(Request::Status);
            let stop = request(Request::Stop);
            assert!(stop.ok);
            assert_eq!(rejected.value["code"], "E_HOST_BUSY");
            assert_eq!(status.value["rejected"], 1);
            assert_eq!(status.value["queued"], 0);
        });
    }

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
