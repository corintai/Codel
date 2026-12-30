//! Process-local compilation reuse and atomic publication of immutable snapshots.
mod reload;
use crate::{Error, Policy, Result, Value};
#[cfg(feature = "runtime")]
use crate::{Repository, ResourceConfig, Runtime, RuntimeContext};
use codel_compiler::{compile_with_dependencies, read, source_digest};
use reload::{changes, Inputs, Stamp, Worker};
pub use reload::{ReloadConfig, ReloadMode, ReloadStatus};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

struct Compiled {
    entry: String,
    input: String,
    files: BTreeMap<String, String>,
    policy: Policy,
}

/// A preparation transaction. Only dependencies of the last successful load
/// and the current candidate are eligible for reuse.
pub struct CompilationCache<'a> {
    previous: &'a [Arc<Compiled>],
    next: Vec<Arc<Compiled>>,
    inputs: Inputs,
}

impl CompilationCache<'_> {
    pub(crate) fn empty() -> Self {
        Self {
            previous: &[],
            next: Vec::new(),
            inputs: Inputs::new(),
        }
    }

    pub fn compile(
        &mut self,
        entry: &str,
        input: &str,
        load: impl Fn(&str) -> Result<String>,
    ) -> Result<Policy> {
        self.compiled(entry, input, load).map(|c| c.policy.clone())
    }

    fn compiled(
        &mut self,
        entry: &str,
        input: &str,
        load: impl Fn(&str) -> Result<String>,
    ) -> Result<Arc<Compiled>> {
        let digest = source_digest(input);
        // A cache miss used to reopen files read while comparing the old
        // graph. Keep this attempt's sources private and consume them once.
        let mut probed = BTreeMap::new();
        let found = self
            .next
            .iter()
            .chain(self.previous)
            .find(|c| {
                c.entry == entry
                    && c.input == digest
                    && c.files.iter().all(|(name, hash)| {
                        let probe = probed
                            .entry(name.clone())
                            .or_insert_with(|| load(name).map(|text| (source_digest(&text), text)));
                        probe.as_ref().is_ok_and(|(digest, _)| digest == hash)
                    })
            })
            .cloned();
        let compiled = match found {
            Some(c) => c,
            None => {
                let probed = std::cell::RefCell::new(probed);
                let (program, files) = compile_with_dependencies(&[entry], input, |name| {
                    match probed.borrow_mut().remove(name) {
                        Some(source) => source.map(|(_, text)| text),
                        None => load(name),
                    }
                })?;
                Arc::new(Compiled {
                    entry: entry.into(),
                    input: digest,
                    files,
                    policy: Policy::compiled(program),
                })
            }
        };
        if !self.next.iter().any(|c| Arc::ptr_eq(c, &compiled)) {
            self.next.push(compiled.clone());
        }
        Ok(compiled)
    }

    pub fn load(&mut self, root: &Path, entry: &str, input: &str) -> Result<Policy> {
        let root = absolute(root)?;
        let root = root.as_path();
        let input_path = root.join(input);
        let contract = read(root, input).inspect_err(|_| self.track_file(&input_path))?;
        let stamp = Stamp::source(&input_path, &contract);
        self.inputs.insert(input_path, stamp);
        let dependencies = std::cell::RefCell::new(Inputs::new());
        let policy = self.compiled(entry, &contract, |name| {
            let path = root.join(name);
            let source = read(root, name);
            let stamp = match &source {
                Ok(text) => Stamp::source(&path, text),
                Err(_) => Stamp::read(&path),
            };
            dependencies.borrow_mut().insert(path, stamp);
            source
        });
        let mut dependencies = dependencies.into_inner();
        if let Ok(compiled) = &policy {
            // Probing the old cache may have read imports the new graph dropped.
            for name in compiled.files.keys() {
                let path = root.join(name);
                if let Some(stamp) = dependencies.remove(&path) {
                    self.inputs.insert(path, stamp);
                }
            }
        } else {
            self.inputs.extend(dependencies);
        }
        policy.map(|c| c.policy.clone())
    }

    /// Track a host-controlled file, e.g. a pointer to an immutable release.
    /// Call before the read so a concurrent edit cannot be lost.
    pub fn track_file(&mut self, path: &Path) {
        let normalized = path
            .parent()
            .and_then(|parent| {
                let parent = if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
                Some(parent.canonicalize().ok()?.join(path.file_name()?))
            })
            .unwrap_or_else(|| path.to_owned());
        self.inputs
            .insert(normalized.clone(), Stamp::read(&normalized));
    }

    fn entry<'a>(&mut self, root: &Path, entry: &'a str, input: &str) -> Result<&'a str> {
        if entry == "registry.yaml" && input == "input-schema.yaml" {
            for name in ["registry.yaml", "registry.yml", "registry.cdl"] {
                self.track_file(&root.join(name));
            }
        }
        Policy::entry_for_files(root, entry, input)
    }

    #[cfg(feature = "runtime")]
    pub fn load_with(
        &mut self,
        root: &Path,
        validate: impl FnOnce(&Policy, &ResourceConfig, Option<&Value>) -> Result<RuntimeContext>,
    ) -> Result<Repository> {
        let entry = self.entry(root, "registry.yaml", "input-schema.yaml")?;
        let policy = self.load(root, entry, "input-schema.yaml")?;
        self.track_file(&root.join("resources.yaml"));
        let document = Repository::resources(root)?;
        Repository::prepare(root, policy, document.as_deref(), validate)
    }

    #[cfg(feature = "runtime")]
    pub fn from_sources_with(
        &mut self,
        base: &Path,
        entry: &str,
        input: &str,
        files: &BTreeMap<String, String>,
        validate: impl FnOnce(&Policy, &ResourceConfig, Option<&Value>) -> Result<RuntimeContext>,
    ) -> Result<Repository> {
        let policy = self.compile(entry, input, |name| {
            files
                .get(name)
                .cloned()
                .ok_or_else(|| crate::err("E_INVALID_IMPORT", name).stage("resolve"))
        })?;
        Repository::prepare(
            base,
            policy,
            files.get("resources.yaml").map(String::as_str),
            validate,
        )
    }
}

/// A policy and the optional runtime prepared for exactly that policy.
pub struct Snapshot {
    pub policy: Policy,
    #[cfg(feature = "runtime")]
    pub runtime: Option<Runtime>,
}

impl Snapshot {
    /// Fixed snapshot for clients that can choose a provider at execution time.
    #[cfg(feature = "runtime")]
    pub fn load_files(
        root: &Path,
        entry: &str,
        input: &str,
        resources: Option<&Path>,
    ) -> Result<Self> {
        let policy = Policy::load(root, Policy::entry_for_files(root, entry, input)?, input)?;
        let runtime = resources.map(|path| policy.runtime(path)).transpose()?;
        let policy = match &runtime {
            Some(rt) => policy.with_runtime_types(rt)?,
            None => policy,
        };
        Ok(Self { policy, runtime })
    }

    pub fn revision(&self) -> &str {
        self.policy.revision()
    }
    pub fn execute(&self, facts: Value, as_of: i64) -> Result<Value> {
        #[cfg(feature = "runtime")]
        if let Some(rt) = &self.runtime {
            return self.policy.execute(facts, as_of, rt);
        }
        self.policy.execute(facts, as_of, &crate::Unbound)
    }
}

#[derive(Debug)]
pub enum ReloadError<E = Error> {
    Busy,
    Stale,
    Invalid(E),
}
impl<E: std::fmt::Display> std::fmt::Display for ReloadError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("reload already in progress"),
            Self::Stale => f.write_str("snapshot precondition failed"),
            Self::Invalid(e) => e.fmt(f),
        }
    }
}
impl<E: std::error::Error + 'static> std::error::Error for ReloadError<E> {}

type Loader<T, E> = dyn Fn(&mut CompilationCache<'_>) -> std::result::Result<T, E> + Send + Sync;

/// A single publication unit. A custom loader can prepare several policies
/// and application metadata together without exposing a partial update.
pub struct Engine<T = Snapshot, E = Error> {
    worker: Option<Worker>,
    core: Arc<Core<T, E>>,
}
struct Core<T, E> {
    loader: Box<Loader<T, E>>,
    active: RwLock<Published<T>>,
    cache: Mutex<Vec<Arc<Compiled>>>,
}
struct Published<T> {
    snapshot: Arc<T>,
    status: ReloadStatus,
    inputs: Arc<Inputs>,
    published_inputs: Arc<Inputs>,
}

impl<T, E: 'static> Engine<T, E> {
    pub fn with_loader(
        loader: impl Fn(&mut CompilationCache<'_>) -> std::result::Result<T, E> + Send + Sync + 'static,
    ) -> std::result::Result<Self, E> {
        let mut cache = CompilationCache::empty();
        let first = loader(&mut cache)?;
        let inputs = Arc::new(cache.inputs);
        Ok(Self {
            worker: None,
            core: Arc::new(Core {
                loader: Box::new(loader),
                active: RwLock::new(Published {
                    snapshot: Arc::new(first),
                    status: ReloadStatus::default(),
                    inputs: inputs.clone(),
                    published_inputs: inputs,
                }),
                cache: Mutex::new(cache.next),
            }),
        })
    }

    pub fn snapshot(&self) -> Arc<T> {
        self.core.active.read().unwrap().snapshot.clone()
    }

    /// Compare tracked sources with the last load attempt by content. A host
    /// requiring fresh reads should also check the last reload result, since
    /// a failed attempt leaves the previous snapshot published.
    pub fn inputs_changed(&self) -> bool {
        !changes(&self.core.inputs()).is_empty()
    }

    /// Read status and snapshot together so the reported revision cannot race a reload.
    pub fn snapshot_with_status(
        &self,
        revision: impl FnOnce(&T) -> &str,
    ) -> (Arc<T>, ReloadStatus) {
        let (snapshot, mut status) = {
            let active = self.core.active.read().unwrap();
            (active.snapshot.clone(), active.status.clone())
        };
        status.revision = revision(&snapshot).to_owned();
        (snapshot, status)
    }

    pub fn reload(&self) -> std::result::Result<Arc<T>, ReloadError<E>> {
        self.reload_if(|_| true)
    }

    pub fn reload_if(
        &self,
        accept: impl FnOnce(&T) -> bool,
    ) -> std::result::Result<Arc<T>, ReloadError<E>> {
        self.core.refresh(accept, None)
    }
}

impl<T, E: 'static> Core<T, E> {
    fn inputs(&self) -> Arc<Inputs> {
        self.active.read().unwrap().inputs.clone()
    }

    fn refresh(
        &self,
        accept: impl FnOnce(&T) -> bool,
        expected: Option<&Inputs>,
    ) -> std::result::Result<Arc<T>, ReloadError<E>> {
        let mut previous = match self.cache.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Err(ReloadError::Busy),
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        };
        let current = self.active.read().unwrap().snapshot.clone();
        if !accept(&current) || expected.is_some_and(|e| changes(&self.inputs()) != *e) {
            return Err(ReloadError::Stale);
        }
        let mut cache = CompilationCache {
            previous: &previous,
            ..CompilationCache::empty()
        };
        let candidate = (self.loader)(&mut cache);
        if expected.is_some_and(|pending| {
            changes(&self.inputs()) != *pending || !changes(&cache.inputs).is_empty()
        }) {
            // A file changed while compiling. Debounce the latest version.
            return Err(ReloadError::Stale);
        }
        let next = match candidate {
            Ok(snapshot) => Arc::new(snapshot),
            Err(error) => {
                // Also remember missing imports discovered while preparing a
                // rejected candidate, so creating them can repair it.
                let mut inputs = (*self.active.read().unwrap().published_inputs).clone();
                // The monitor already checked these stamps. A manual reload
                // must not acknowledge an edit it did not read.
                if let Some(pending) = expected {
                    inputs.extend(pending.clone());
                }
                inputs.extend(cache.inputs);
                let code = (&error as &dyn std::any::Any)
                    .downcast_ref::<Error>()
                    .map(|e| e.code.to_string())
                    .unwrap_or_else(|| "E_RELOAD".into());
                let mut active = self.active.write().unwrap();
                active.inputs = Arc::new(inputs);
                active.status.record(Some(code));
                return Err(ReloadError::Invalid(error));
            }
        };
        {
            let mut active = self.active.write().unwrap();
            active.snapshot = next.clone();
            active.inputs = Arc::new(cache.inputs);
            active.published_inputs = active.inputs.clone();
            active.status.record(None);
        }
        *previous = cache.next;
        drop(previous);
        drop(current);
        Ok(next)
    }
}

pub struct EngineBuilder {
    root: PathBuf,
    config: ReloadConfig,
    #[cfg(feature = "runtime")]
    home: Option<crate::RuntimeHome>,
}
impl EngineBuilder {
    /// Explicit opt-in to a separate, operator-controlled resource directory.
    #[cfg(feature = "runtime")]
    pub fn home(mut self, root: impl Into<PathBuf>) -> Self {
        self.home = Some(crate::RuntimeHome::new(root));
        self
    }

    pub fn repository(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = root.into();
        self
    }
    pub fn watch(mut self) -> Self {
        self.config.mode = ReloadMode::Watch;
        self
    }
    pub fn poll(mut self) -> Self {
        self.config.mode = ReloadMode::Poll;
        self
    }
    pub fn debounce(mut self, duration: std::time::Duration) -> Self {
        self.config.debounce_ms = duration.as_millis().try_into().unwrap_or(u64::MAX);
        self
    }
    pub fn poll_interval(mut self, duration: std::time::Duration) -> Self {
        self.config.poll_interval_ms = duration.as_millis().try_into().unwrap_or(u64::MAX);
        self
    }
    pub fn reload_config(mut self, config: ReloadConfig) -> Self {
        self.config = config;
        self
    }
    pub fn build(self) -> Result<Engine> {
        self.config.validate()?;
        let root = absolute(&self.root)?;
        #[cfg(feature = "runtime")]
        if let Some(home) = self.home {
            return Engine::open_files(
                &root,
                "registry.yaml",
                "input-schema.yaml",
                Some(&home.resources_path()),
            )?
            .with_reload(self.config, &root);
        }
        Engine::open(&root)?.with_reload(self.config, &root)
    }
}

fn absolute(path: &Path) -> Result<std::path::PathBuf> {
    path.canonicalize()
        .map_err(|e| crate::err("E_INVALID_IMPORT", e.to_string()))
}

impl Policy {
    fn entry_for_files<'a>(root: &Path, entry: &'a str, input: &str) -> Result<&'a str> {
        if entry == "registry.yaml" && input == "input-schema.yaml" {
            Self::repository_entry(root)
        } else {
            Ok(entry)
        }
    }
}

impl Engine {
    pub fn builder() -> EngineBuilder {
        EngineBuilder {
            root: PathBuf::from("."),
            config: ReloadConfig::default(),
            #[cfg(feature = "runtime")]
            home: None,
        }
    }
    pub fn reload_status(&self) -> ReloadStatus {
        self.snapshot_with_status(Snapshot::revision).1
    }
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        Self::open_files(root.as_ref(), "registry.yaml", "input-schema.yaml", None)
    }

    /// Use the native runtime when enabled, validating every required binding.
    pub fn open_files(
        root: &Path,
        entry: &str,
        input: &str,
        resources: Option<&Path>,
    ) -> Result<Self> {
        let resources = resources.map(absolute).transpose()?;
        #[cfg(not(feature = "runtime"))]
        if resources.is_some() {
            return Err(crate::err("E_BINDING", "enable the runtime feature"));
        }
        let resource_path = resources.clone();
        Self::open_using(root, entry, input, resource_path, move |_root, policy| {
            #[cfg(feature = "runtime")]
            let runtime = match &resources {
                Some(path) => policy.runtime(path)?,
                None => {
                    let runtime = Runtime::default();
                    policy.check_runtime(&runtime)?;
                    runtime
                }
            };
            #[cfg(feature = "runtime")]
            let policy = policy.with_runtime_types(&runtime)?;
            Ok(Snapshot {
                policy,
                #[cfg(feature = "runtime")]
                runtime: Some(runtime),
            })
        })
    }

    /// Use caller-supplied providers for every version, including after reload.
    pub fn open_for_provider(root: &Path, entry: &str, input: &str) -> Result<Self> {
        Self::open_using(root, entry, input, None, |_root, policy| {
            Ok(Snapshot {
                policy,
                #[cfg(feature = "runtime")]
                runtime: None,
            })
        })
    }

    /// Load policy files against an immutable, host-supplied JSON object.
    /// Use with_loader when the host also wants to reread a database on reload.
    #[cfg(feature = "runtime")]
    pub fn open_document(
        root: &Path,
        entry: &str,
        input: &str,
        resources: Value,
        base: &Path,
    ) -> Result<Self> {
        let base = std::path::absolute(base)
            .map_err(|_| crate::err("E_BINDING", "invalid resource base"))?;
        Self::open_using(root, entry, input, None, move |_, policy| {
            let config = ResourceConfig::from_value(&resources)?;
            let runtime = Runtime::from_resources(config, &base)?;
            policy.check_runtime(&runtime)?;
            Ok(Snapshot {
                policy: policy.with_runtime_types(&runtime)?,
                runtime: Some(runtime),
            })
        })
    }

    fn open_using(
        root: &Path,
        entry: &str,
        input: &str,
        resource_path: Option<PathBuf>,
        prepare: impl Fn(&Path, Policy) -> Result<Snapshot> + Send + Sync + 'static,
    ) -> Result<Self> {
        let root = absolute(root)?;
        let entry = entry.to_owned();
        let input = input.to_owned();
        Self::with_loader(move |cache| {
            let name = cache.entry(&root, &entry, &input)?;
            if let Some(path) = resource_path.as_deref() {
                cache.track_file(path);
            }
            prepare(&root, cache.load(&root, name, &input)?)
        })
    }

    pub fn revision(&self) -> String {
        self.snapshot().revision().to_owned()
    }
    pub fn execute(&self, facts: Value, as_of: i64) -> Result<Value> {
        self.snapshot().execute(facts, as_of)
    }
}

#[cfg(test)]
mod tests;
