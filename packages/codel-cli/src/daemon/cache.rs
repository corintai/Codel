use super::Prepared;
use crate::{json, Cli, Command, Path, PathBuf, Policy, PolicyArgs, Report};
use codel::{Engine, ReloadError};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const CAPACITY: usize = 32;

#[derive(Clone, PartialEq)]
struct Key {
    root: PathBuf,
    entry: Option<String>,
    input: String,
}

impl Key {
    fn open(&self) -> codel::Result<Engine<Prepared>> {
        let key = self.clone();
        Engine::with_loader(move |cache| {
            let entry = match &key.entry {
                Some(entry) => entry.as_str(),
                None => {
                    for name in ["registry.yaml", "registry.yml", "registry.cdl"] {
                        cache.track_file(&key.root.join(name));
                    }
                    Policy::repository_entry(&key.root)?
                }
            };
            cache.load(&key.root, entry, &key.input).map(Prepared::new)
        })
    }
}

#[derive(Default)]
struct Slot {
    engine: Option<Engine<Prepared>>,
    hits: u64,
    error: Option<codel::Error>,
}

impl Slot {
    fn pin(&mut self, key: &Key, force: bool) -> codel::Result<Arc<Prepared>> {
        let result = self.refresh(key, force);
        self.error = result.as_ref().err().cloned();
        result
    }

    fn refresh(&mut self, key: &Key, force: bool) -> codel::Result<Arc<Prepared>> {
        let engine = match &self.engine {
            None => self.engine.insert(key.open()?),
            Some(engine) => {
                if !force && self.error.is_none() && !engine.inputs_changed() {
                    self.hits += 1;
                    return Ok(engine.snapshot());
                }
                engine.reload().map_err(|err| match err {
                    ReloadError::Invalid(e) => e,
                    other => codel::err("E_RELOAD", other.to_string()),
                })?;
                engine
            }
        };
        // A file may have changed during compilation. Never execute a mixed
        // version or silently use the previous publication after a failed edit.
        if engine.inputs_changed() {
            return Err(codel::err(
                "E_RELOAD",
                "policy changed while loading, retry",
            ));
        }
        Ok(engine.snapshot())
    }
}

type Entry = (Key, Arc<Mutex<Slot>>);

#[derive(Default)]
pub(super) struct Cache(Mutex<VecDeque<Entry>>);

impl Cache {
    fn pin(&self, args: &PolicyArgs) -> codel::Result<Arc<Prepared>> {
        let key = Key {
            root: args
                .source
                .root
                .canonicalize()
                .map_err(|_| codel::err("E_INVALID_IMPORT", "missing policy directory"))?,
            entry: args.source.entry.clone(),
            input: args.input.clone(),
        };
        let slot = {
            let mut entries = self.0.lock().unwrap();
            let slot = entries
                .iter()
                .position(|(k, _)| *k == key)
                .and_then(|i| entries.remove(i))
                .map(|(_, slot)| slot)
                .unwrap_or_default();
            entries.push_front((key.clone(), Arc::clone(&slot)));
            entries.truncate(CAPACITY);
            slot
        };
        // Only loads of the same policy serialize. Evaluation holds an Arc,
        // never the cache lock or writer permit.
        let result = slot.lock().unwrap().pin(&key, false);
        result
    }

    pub(super) fn poll(&self) {
        let entries = self.0.lock().unwrap().clone();
        for (key, slot) in entries {
            if let Ok(mut state) = slot.try_lock() {
                if state.engine.as_ref().is_some_and(Engine::inputs_changed) {
                    let _ = state.pin(&key, true);
                }
            }
        }
    }

    pub(super) fn status(&self, reload: bool) -> Report {
        let entries = self.0.lock().unwrap().clone();
        let mut policies = Vec::new();
        let mut failure = None;
        for (key, slot) in entries {
            let mut state = if reload {
                slot.lock().unwrap()
            } else if let Ok(state) = slot.try_lock() {
                state
            } else {
                policies.push(json!({"policy":key.root, "entry":key.entry, "input":key.input, "refreshing":true}));
                continue;
            };
            if reload {
                if let Err(err) = state.pin(&key, true) {
                    // A broken policy must not prevent other roots from refreshing.
                    failure.get_or_insert(err);
                }
            }
            let snapshot = state
                .engine
                .as_ref()
                .map(|engine| engine.snapshot_with_status(|p| p.policy.revision()).1);
            policies.push(json!({
                "policy": key.root, "entry": key.entry, "input": key.input,
                "revision": snapshot.as_ref().map(|s| &s.revision),
                "reloads": snapshot.as_ref().map_or(0, |s| s.attempts),
                "hits": state.hits, "error": state.error.as_ref().map(|e| &e.code),
            }));
        }
        if let Some(err) = failure {
            return Err(err.into());
        }
        Ok(json!({"running": true, "pid": std::process::id(), "policies": policies}))
    }

    pub(super) fn run(&self, mut cli: Cli, cwd: &Path) -> Report {
        if !cwd.is_absolute() {
            return Err("absolute client working directory required".into());
        }
        // Policy-relative paths (facts, expected) remain relative to the
        // policy. All other file arguments belong to the calling shell.
        let resolve = |p: &mut PathBuf| *p = cwd.join(&*p);
        if let Some(home) = &mut cli.home {
            resolve(home);
        }
        match &mut cli.command {
            Command::Compile { catalog, .. } | Command::Lint { catalog, .. } => {
                catalog.iter_mut().for_each(resolve)
            }
            Command::Test {
                fixture, catalog, ..
            } => fixture.iter_mut().chain(catalog).for_each(resolve),
            Command::Execute {
                fixture,
                bindings,
                catalog,
                ..
            } => fixture
                .iter_mut()
                .chain(bindings)
                .chain(catalog)
                .for_each(resolve),
            Command::Explain {
                failure_profile,
                fixture,
                bindings,
                record,
                catalog,
                ..
            } => fixture
                .iter_mut()
                .chain(bindings)
                .chain(failure_profile)
                .chain(record)
                .chain(catalog)
                .for_each(resolve),
            Command::Replay {
                record, catalog, ..
            } => {
                resolve(record);
                catalog.iter_mut().for_each(resolve);
            }
            _ => {}
        }
        let args = cli
            .command
            .cached_policy()
            .ok_or("command unavailable in daemon")?;
        resolve(&mut args.source.root);
        args.prepared = Some(self.pin(args)?);
        crate::run_local(
            cli.command,
            cli.home,
            cli.with_revision,
            cli.evidence,
            cli.offline,
        )
    }
}
