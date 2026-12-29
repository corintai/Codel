//! Filesystem events are hints. Only a digest change to a tracked input can
//! trigger publication. Polling also recovers from coalesced or lost events.
use super::{Core, Engine, Result};
use crate::err;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReloadMode {
    #[default]
    Manual,
    Watch,
    Poll,
}

#[derive(Debug, Copy, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReloadConfig {
    pub mode: ReloadMode,
    pub debounce_ms: u64,
    pub poll_interval_ms: u64,
}
impl Default for ReloadConfig {
    fn default() -> Self {
        Self {
            mode: ReloadMode::Manual,
            debounce_ms: 500,
            poll_interval_ms: 5000,
        }
    }
}
impl ReloadConfig {
    pub fn validate(&self) -> Result<()> {
        if self.poll_interval_ms == 0
            || self.poll_interval_ms > 86_400_000
            || self.debounce_ms > 86_400_000
        {
            return Err(err(
                "E_RELOAD_CONFIG",
                "poll interval must be positive and both durations at most one day",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ReloadStatus {
    pub mode: ReloadMode,
    pub status: &'static str,
    pub revision: String,
    pub last_reload_at: Option<String>,
    pub last_reload_success: Option<bool>,
    pub last_error: Option<String>,
    pub attempts: u64,
}
impl Default for ReloadStatus {
    fn default() -> Self {
        Self {
            mode: ReloadMode::Manual,
            status: "manual",
            revision: String::new(),
            last_reload_at: None,
            last_reload_success: None,
            last_error: None,
            attempts: 0,
        }
    }
}
impl ReloadStatus {
    pub(super) fn record(&mut self, error: Option<String>) {
        let now: chrono::DateTime<chrono::Utc> = SystemTime::now().into();
        self.last_reload_at = Some(now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        self.last_reload_success = Some(error.is_none());
        self.last_error = error;
        self.attempts += 1;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stamp {
    Missing,
    Unavailable,
    Hash([u8; 32]),
}

impl Stamp {
    pub(super) fn read(path: &Path) -> Self {
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::Missing,
            Ok(m) if m.is_file() => m,
            _ => return Self::Unavailable,
        };
        if meta.len() > 64 << 20 || !path.canonicalize().is_ok_and(|p| p == path) {
            return Self::Unavailable;
        }
        use std::io::Read;
        let mut hash = Sha256::new();
        match fs::File::open(path)
            .and_then(|f| std::io::copy(&mut f.take((64 << 20) + 1), &mut hash))
        {
            Ok(n) if n <= 64 << 20 => Self::Hash(hash.finalize().into()),
            _ => Self::Unavailable,
        }
    }
    pub(super) fn source(path: &Path, text: &str) -> Self {
        // The compiler caps individual reads. Never treat a truncated prefix
        // as the digest of an oversized file rejected during validation.
        if text.len() > (1 << 20) {
            return Self::read(path);
        }
        Self::Hash(Sha256::digest(text.as_bytes()).into())
    }
}
pub(super) type Inputs = BTreeMap<PathBuf, Stamp>;

pub(super) fn changes(inputs: &Inputs) -> Inputs {
    inputs
        .iter()
        .filter_map(|(path, previous)| {
            let current = Stamp::read(path);
            (current != *previous).then(|| (path.clone(), current))
        })
        .collect()
}

/// The worker owns the core, never the Engine/worker handle. Dropping the
/// engine wakes the worker even during a long debounce or poll interval.
pub(super) struct Worker {
    stop: Arc<AtomicBool>,
    wake: mpsc::SyncSender<()>,
    thread_id: thread::ThreadId,
    stopped: std::sync::Mutex<mpsc::Receiver<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if self.thread_id != thread::current().id() {
            // A disconnected channel also releases us if the loader panics.
            let _ = self.stopped.get_mut().unwrap().recv();
        }
    }
}

impl<T: Send + Sync + 'static, E: 'static> Engine<T, E> {
    /// Start automatic reload for a directory or an individual manifest.
    /// Custom loaders track additional files via CompilationCache::track_file.
    pub fn with_reload(mut self, config: ReloadConfig, source: impl AsRef<Path>) -> Result<Self> {
        config.validate()?;
        if self.worker.is_some() {
            return Err(err("E_RELOAD_CONFIG", "monitor already started"));
        }
        if config.mode == ReloadMode::Manual {
            return Ok(self);
        }
        let source = source.as_ref();
        let inputs = self.core.inputs();
        if inputs.is_empty() {
            return Err(err("E_RELOAD_CONFIG", "loader did not track any files"));
        }
        let (wake, rx) = mpsc::sync_channel(1);
        let mut watcher = None;
        if config.mode == ReloadMode::Watch {
            let signal = wake.clone();
            let observed = Arc::downgrade(&self.core);
            let error = |_: notify::Error| err("E_RELOAD_WATCH", "cannot watch policy source");
            let mut notify = RecommendedWatcher::new(
                move |event: notify::Result<notify::Event>| {
                    if let Ok(event) = event {
                        if event.kind.is_access() {
                            return;
                        }
                        let Some(core) = observed.upgrade() else {
                            return;
                        };
                        let files = core.inputs();
                        if !event.need_rescan()
                            && !event.paths.is_empty()
                            && !event
                                .paths
                                .iter()
                                .any(|path| files.keys().any(|file| file.starts_with(path)))
                        {
                            return;
                        }
                    }
                    let _ = signal.try_send(());
                },
                notify::Config::default().with_follow_symlinks(false),
            )
            .map_err(error)?;
            let recursive = source.is_dir();
            let root = if recursive {
                source
            } else {
                source
                    .parent()
                    .ok_or_else(|| err("E_RELOAD_WATCH", "missing parent"))?
            };
            // An optional input can be absent together with its parent (e.g.
            // config/<set>/resources.yaml). Keep tracking the file's digest, but
            // subscribe to its nearest existing ancestor so a later creation
            // and subsequent edits are visible even between polling intervals.
            let mut roots = BTreeMap::from([(root, recursive)]);
            for input in inputs.keys().filter(|path| !path.starts_with(root)) {
                let Some(parent) = input.parent() else {
                    continue;
                };
                for directory in parent.ancestors() {
                    match directory.try_exists() {
                        Ok(false) => continue,
                        Ok(true) if directory.is_dir() => {
                            let nested = directory != parent;
                            // Avoid recursively monitoring the whole filesystem.
                            // Digest polling still covers this exceptional case.
                            if nested && directory.parent().is_none() {
                                break;
                            }
                            roots
                                .entry(directory)
                                .and_modify(|r| *r |= nested)
                                .or_insert(nested);
                            break;
                        }
                        _ => return Err(err("E_RELOAD_WATCH", "invalid input directory")),
                    }
                }
            }
            // Install all roots in one transaction. On macOS each separate
            // watch() would stop, join and restart the FSEvents stream.
            let mut paths = notify.paths_mut();
            for (directory, recursive) in roots {
                let mode = if recursive {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                paths.add(directory, mode).map_err(error)?;
            }
            paths.commit().map_err(error)?;
            watcher = Some(notify);
        }
        {
            let mut active = self.core.active.write().unwrap();
            active.status.mode = config.mode;
            active.status.status = if config.mode == ReloadMode::Watch {
                "watching"
            } else {
                "polling"
            };
        }
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = stop.clone();
        let core = self.core.clone();
        let (done, stopped) = mpsc::channel();
        let task = thread::Builder::new()
            .name("codel-reload".into())
            .spawn(move || {
                monitor(core, config, shutdown, rx);
                // No more reloads are possible and the worker has released the
                // core. FSEvents may block for seconds draining a native stream.
                // Let this thread finish that cleanup without retaining a policy.
                #[cfg(not(target_os = "macos"))]
                drop(watcher);
                let _ = done.send(());
                #[cfg(target_os = "macos")]
                drop(watcher);
            })
            .map_err(|_| err("E_RELOAD_WATCH", "cannot start reload worker"))?;
        self.worker = Some(Worker {
            stop,
            wake,
            thread_id: task.thread().id(),
            stopped: std::sync::Mutex::new(stopped),
        });
        Ok(self)
    }
}

fn monitor<T, E: 'static>(
    core: Arc<Core<T, E>>,
    config: ReloadConfig,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<()>,
) {
    let poll = Duration::from_millis(config.poll_interval_ms);
    let debounce = Duration::from_millis(config.debounce_ms);
    let mut pending = Inputs::new();
    let mut deadline = Instant::now();
    let mut wait = Duration::ZERO;
    loop {
        let _ = rx.recv_timeout(wait);
        if stop.load(Ordering::Acquire) {
            break;
        }
        let diff = changes(&core.inputs());
        if diff.is_empty() {
            pending.clear();
            wait = poll;
            continue;
        }
        if diff != pending {
            pending = diff;
            deadline = Instant::now() + debounce;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            wait = remaining.min(poll);
            continue;
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        // Serialize automatic and explicit reloads. Recheck after acquiring
        // the writer permit, since a manual reload may have already won.
        match core.refresh(|_| true, Some(&pending)) {
            Err(super::ReloadError::Busy) => wait = Duration::from_millis(25),
            _ => {
                pending.clear();
                wait = Duration::ZERO;
            }
        }
    }
}
