//! Codel's optional standard Provider. Bindings are trusted deployment input,
//! deliberately separate from the compiled policy and replay tape.
mod freshness;
mod local;
mod state;
use codel_connectors::{invalid, stale, Endpoint, Request, Source};
use codel_engine::{BatchReader, Call, Provider, StaticList};
use codel_lang::{err, json, Error, Program, Result, V};
pub use freshness::Proofs;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    path::Path,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

type Map<T> = BTreeMap<String, T>;

/// Replay consumes the original Codel tape. Freshness metadata is audit evidence,
/// kept separate from the values consumed by the engine.
#[derive(serde::Serialize)]
pub struct RuntimeRecord {
    #[serde(flatten)]
    pub record: codel_engine::Record,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub feature_freshness: Map<V>,
}
impl From<codel_engine::Record> for RuntimeRecord {
    fn from(record: codel_engine::Record) -> Self {
        Self {
            record,
            feature_freshness: Map::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ModelBinding {
    Http(Box<codel_inference::HttpConfig>),
    Local(Box<codel_inference::Model>),
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    services: Map<Endpoint>,
    providers: Map<Endpoint>,
    lists: Map<StaticList>,
    list_files: Map<local::FileList>,
    models: Map<ModelBinding>,
    graphs: Map<local::Graph>,
    contents: Map<local::Detector>,
    states: Map<state::Store>,
    freshness: Map<freshness::Freshness>,
    datasources: Map<codel_connectors::SourceConfig>,
}

#[derive(Default)]
pub struct Runtime {
    config: Config,
    sources: Map<Source>,
    models: Map<codel_inference::Model>,
    remote: Map<codel_inference::HttpModel>,
    headers: Map<String>,
    custom: Map<std::sync::Arc<dyn Provider>>,
}

fn executor() -> Result<&'static tokio::runtime::Runtime> {
    static EXECUTOR: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    if EXECUTOR.get().is_none() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(
                std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 16)),
            )
            .enable_all()
            .build()
            .map_err(|_| invalid())?;
        if let Err(other) = EXECUTOR.set(rt) {
            other.shutdown_background();
        }
    }
    EXECUTOR.get().ok_or_else(invalid)
}
fn wait<F, T>(until: Instant, future: F) -> Result<T>
where
    F: Future<Output = Result<T>> + Send,
    T: Send,
{
    let rt = executor()?;
    let run = || {
        rt.block_on(async {
            tokio::time::timeout_at(until.into(), future)
                .await
                .map_err(|_| err("E_EXECUTION_LIMIT", "decision deadline"))?
        })
    };
    // A synchronous Provider can be embedded inside another Tokio runtime.
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(run)
        }
        Ok(_) => std::thread::scope(|s| s.spawn(run).join().map_err(|_| invalid())?),
        Err(_) => run(),
    }
}
impl Runtime {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).map_err(|_| err("E_BINDING", "cannot read bindings file"))?;
        Self::from_json(&bytes, path.parent().unwrap_or(Path::new(".")))
    }
    pub fn from_json(data: &[u8], base: &Path) -> Result<Self> {
        let mut config: Config = serde_json::from_slice(data).map_err(|e| {
            err(
                "E_BINDING",
                format!(
                    "invalid bindings at line {} column {}",
                    e.line(),
                    e.column()
                ),
            )
        })?;
        for ep in config.providers.values().chain(config.services.values()) {
            ep.validate()?;
        }
        for rule in config.freshness.values() {
            rule.check()?;
        }
        for detector in config.contents.values_mut() {
            detector.prepare()?;
        }
        for graph in config.graphs.values_mut() {
            graph.prepare()?;
        }
        for list in config.list_files.values_mut() {
            list.path = base.join(&list.path);
        }
        for state in config.states.values_mut() {
            state.prepare(base)?;
        }
        let mut sources = Map::new();
        if !config.datasources.is_empty() {
            let _entered = executor()?.enter();
            for (name, cfg) in std::mem::take(&mut config.datasources) {
                if config.providers.contains_key(&name) {
                    return Err(invalid());
                }
                sources.insert(name, Source::open(cfg)?);
            }
        }
        for name in config
            .states
            .keys()
            .chain(config.lists.keys())
            .chain(config.list_files.keys())
            .chain(config.models.keys())
            .chain(config.graphs.keys())
            .chain(config.contents.keys())
        {
            if config.providers.contains_key(name) || sources.contains_key(name) {
                return Err(invalid());
            }
        }
        if config
            .lists
            .keys()
            .any(|k| config.list_files.contains_key(k))
        {
            return Err(invalid());
        }
        let mut remote = Map::new();
        let mut models = Map::new();
        for (name, binding) in std::mem::take(&mut config.models) {
            match binding {
                ModelBinding::Http(cfg) => {
                    remote.insert(name, cfg.open(base)?);
                }
                ModelBinding::Local(mut model) => {
                    model.prepare(base)?;
                    wait(Instant::now() + Duration::from_secs(30), model.warm())?;
                    models.insert(name, *model);
                }
            }
        }
        Ok(Self {
            config,
            models,
            remote,
            sources,
            ..Self::default()
        })
    }
    /// Add an application provider alongside the standard bindings without shadowing one.
    pub fn register(&mut self, name: &str, provider: std::sync::Arc<dyn Provider>) -> Result<()> {
        let cfg = &self.config;
        if name.trim().is_empty()
            || self.custom.contains_key(name)
            || self.sources.contains_key(name)
            || cfg.services.contains_key(name)
            || cfg.providers.contains_key(name)
            || self.models.contains_key(name)
            || self.remote.contains_key(name)
            || cfg.contents.contains_key(name)
            || cfg.graphs.contains_key(name)
            || cfg.states.contains_key(name)
            || cfg.lists.contains_key(name)
            || cfg.list_files.contains_key(name)
        {
            return Err(invalid());
        }
        self.custom.insert(name.to_owned(), provider);
        Ok(())
    }
    /// Supply trusted scope headers once, before sharing the runtime.
    pub fn with_scope(mut self, headers: Map<String>) -> Self {
        for source in self.sources.values_mut() {
            source.reset_cache();
        }
        self.headers = headers;
        self
    }
    fn tenant(&self) -> Option<&str> {
        self.headers.get("x-corint-tenant").map(String::as_str)
    }
    fn check_scope(&self) -> Result<()> {
        if let Some(tenant) = self.headers.get("x-corint-tenant") {
            for source in self.sources.values() {
                source.check_tenant(tenant)?;
            }
        }
        Ok(())
    }
    pub fn check(&self, p: &Program, required: &BTreeMap<(String, String), bool>) -> Result<()> {
        let cfg = &self.config;
        self.check_scope()?;
        for id in cfg.freshness.keys() {
            if !p.get("feature", id).is_ok_and(|d| {
                d["enabled"] != false && d["type"] != "EXPRESSION" && d["datasource"].is_string()
            }) {
                return Err(err(
                    "E_BINDING",
                    format!("invalid freshness binding for {id}"),
                ));
            }
        }
        let mut activate = std::collections::BTreeSet::new();
        for ((kind, id), write) in required {
            let d = p.get(kind, id)?;
            let (op, name) = match kind.as_str() {
                "feature" if d["enabled"] == false || d["type"] == "EXPRESSION" => continue,
                "feature" if d["type"] == "LOOKUP" => ("lookup", d["datasource"].as_str()),
                "feature" | "list" => (kind.as_str(), d["datasource"].as_str()),
                "service" => ("service", Some(id.as_str())),
                _ => (kind.as_str(), d["provider"].as_str()),
            };
            let name = name.ok_or_else(invalid)?;
            if self.custom.contains_key(name) {
                continue;
            }
            match op {
                "lookup" | "feature" | "list" if self.sources.contains_key(name) => self.sources
                    [name]
                    .check(op, id, d, op != "list" && cfg.freshness.contains_key(id))?,
                "list" if cfg.lists.contains_key(name) => {
                    if d["reload_interval"].as_u64().unwrap_or(0) > 0 {
                        return Err(err("E_BINDING", "static list cannot refresh"));
                    }
                    cfg.lists[name].validate_mode(local::mode(d))?;
                }
                "list" if cfg.list_files.contains_key(name) => {
                    cfg.list_files[name].lookup(id, d, None)?;
                }
                "graph" if cfg.graphs.contains_key(name) => cfg.graphs[name].check(d)?,
                "content" if cfg.contents.contains_key(name) => cfg.contents[name].check(d)?,
                "model" if self.models.contains_key(name) => self.models[name].check(d)?,
                "model" if self.remote.contains_key(name) => {
                    let model = &self.remote[name];
                    model.check(self.tenant(), d)?;
                    activate.insert(name);
                }
                "state" if cfg.states.contains_key(name) => {}
                _ => {
                    let endpoints = if op == "service" {
                        &cfg.services
                    } else {
                        &cfg.providers
                    };
                    let endpoint = endpoints.get(name).ok_or_else(|| {
                        err("E_BINDING", format!("missing {kind} binding {name}"))
                    })?;
                    endpoint.check(op, d, *write, name)?;
                }
            }
        }
        // Only contact model services once all static checks and tenant checks pass.
        let until = Instant::now() + Duration::from_secs(30);
        for name in activate {
            wait(until, self.remote[name].activate(until))?;
        }
        Ok(())
    }
    /// Release a built-in receipt only after the durable host has finalized its
    /// journal and will never resubmit this transaction ID.
    pub fn forget_receipt(&self, name: &str, transaction: &str) -> Result<()> {
        if let Some(store) = self.config.states.get(name) {
            store.forget(&json!([self.headers, name]).to_string(), transaction)?;
        }
        Ok(())
    }
    pub fn destination(&self, name: &str) -> Option<String> {
        let address = if let Some(store) = self.config.states.get(name) {
            store.destination()
        } else {
            self.config.providers.get(name)?.url.clone()
        };
        Some(format!("{:x}", Sha256::digest(address.as_bytes())))
    }

    /// A durable host can stage commit calls and later ask for the receipt
    /// using the same transaction ID without reissuing the mutation.
    pub fn invoke(
        &self,
        c: &Call,
        transaction: Option<&str>,
        until: Instant,
        status: bool,
        proofs: Option<&Proofs>,
    ) -> Result<V> {
        self.dispatch(c, transaction, until, status, proofs, SystemTime::now())
    }
    /// Hosts may capture the live request clock before admission or journaling.
    pub fn evaluation<'a>(
        &'a self,
        start: SystemTime,
        until: Instant,
        proofs: Option<&'a Proofs>,
    ) -> impl Provider + 'a {
        move |c: &Call| self.dispatch(c, None, until, false, proofs, start)
    }
    /// Only group calls that have already been reached by the engine. Rows can
    /// take different branches and their positions must survive every round.
    fn read_round(&self, calls: &[Call], start: SystemTime, until: Instant) -> Vec<Result<V>> {
        let mut results = vec![Err(invalid()); calls.len()];
        let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, c) in calls.iter().enumerate() {
            if c.kind == "model" && self.remote.contains_key(&c.binding) {
                match self.remote[&c.binding].check(self.tenant(), &c.declaration) {
                    Ok(()) => groups.entry(&c.binding).or_default().push(i),
                    Err(e) => results[i] = Err(e),
                }
            } else if c.kind != "commit" && (c.kind != "service" || c.args["method"] == "GET") {
                results[i] = self.dispatch(c, None, until, false, None, start);
            }
        }
        for (name, indices) in groups {
            for chunk in indices.chunks(128) {
                let rows: Vec<_> = chunk.iter().map(|&i| &calls[i].args).collect();
                let replies = if Instant::now() >= until {
                    Err(err("E_EXECUTION_LIMIT", "decision deadline"))
                } else {
                    wait(until, self.remote[name].predict_batch(&rows, until))
                };
                let replies = replies.unwrap_or_else(|e| vec![Err(e); rows.len()]);
                for (&i, result) in chunk.iter().zip(replies) {
                    results[i] = result;
                }
            }
        }
        results
    }
    fn dispatch(
        &self,
        c: &Call,
        transaction: Option<&str>,
        until: Instant,
        status: bool,
        proofs: Option<&Proofs>,
        start: SystemTime,
    ) -> Result<V> {
        if Instant::now() >= until {
            return Err(err("E_EXECUTION_LIMIT", "decision deadline"));
        }
        if status && (c.kind != "commit" || transaction.is_none()) {
            return Err(invalid());
        }
        let name = &c.binding;
        let cfg = &self.config;
        match c.kind.as_str() {
            "list" if cfg.lists.contains_key(name) => {
                if c.declaration["reload_interval"].as_u64().unwrap_or(0) > 0 {
                    return Err(invalid());
                }
                return cfg.lists[name]
                    .matches(local::mode(&c.declaration), &c.args)
                    .map(V::Bool);
            }
            "list" if cfg.list_files.contains_key(name) => {
                return cfg.list_files[name]
                    .lookup(&c.id, &c.declaration, Some(&c.args))
                    .map(V::Bool)
            }
            "content" if cfg.contents.contains_key(name) => return cfg.contents[name].inspect(c),
            "graph" if cfg.graphs.contains_key(name) => return cfg.graphs[name].traverse(c),
            "state" | "commit" if cfg.states.contains_key(name) => {
                let scope = json!([self.headers, name]).to_string();
                return cfg.states[name].run(&scope, c, transaction, status, until);
            }
            "model" if self.models.contains_key(name) => {
                return wait(until, self.models[name].predict(&c.declaration, &c.args))
            }
            "model" if self.remote.contains_key(name) => {
                let model = &self.remote[name];
                model.check(self.tenant(), &c.declaration)?;
                return wait(until, model.predict(&c.args, until));
            }
            _ => {}
        }
        let rule = cfg
            .freshness
            .get(&c.id)
            .filter(|_| matches!(c.kind.as_str(), "feature" | "lookup"));
        let strict = rule.is_some();
        if let Some(provider) = self.custom.get(name) {
            if status || transaction.is_some() {
                return Err(invalid());
            }
            let result = provider.call(c);
            return match rule {
                None => result,
                Some(rule) => {
                    let data = result.map_err(|e| {
                        if matches!(e.code.as_str(), "E_PROVIDER" | "E_TRANSPORT" | "E_TIMEOUT") {
                            stale()
                        } else {
                            e
                        }
                    })?;
                    codel_connectors::terminal(&data)?;
                    rule.extract(data.to_string().as_bytes(), c, proofs)
                }
            };
        }
        let response = if let Some(source) = self
            .sources
            .get(name)
            .filter(|_| matches!(c.kind.as_str(), "lookup" | "feature" | "list"))
        {
            if let Some(tenant) = self.headers.get("x-corint-tenant") {
                source.check_tenant(tenant)?;
            }
            wait(until, source.read(c, strict, start)).map(|v| v.to_string().into_bytes())
        } else {
            let endpoints = if c.kind == "service" {
                &cfg.services
            } else {
                &cfg.providers
            };
            let ep = endpoints.get(name).ok_or_else(|| {
                if c.kind == "list" {
                    err("E_LIST_UNAVAILABLE", "unbound list")
                } else {
                    invalid()
                }
            })?;
            ep.check(&c.kind, &c.declaration, false, name)?;
            let tx = (c.kind == "commit" && transaction.is_none())
                .then(|| uuid::Uuid::new_v4().to_string());
            wait(
                until,
                ep.send(Request {
                    call: c,
                    headers: &self.headers,
                    strict,
                    transaction: transaction.or(tx.as_deref()),
                    status,
                    deadline: until,
                }),
            )
        };
        let bytes = response.map_err(|e| {
            // An outer deadline can fire after the remote store has committed.
            if c.kind == "commit" && e.code == "E_EXECUTION_LIMIT" {
                return err("E_STATE_COMMIT", "unknown commit outcome");
            }
            if strict && matches!(e.code.as_str(), "E_PROVIDER" | "E_TRANSPORT" | "E_TIMEOUT") {
                stale()
            } else {
                e
            }
        })?;
        if let Some(rule) = rule {
            rule.extract(&bytes, c, proofs)
        } else {
            serde_json::from_slice(&bytes).map_err(|_| invalid())
        }
    }
}
impl Provider for Runtime {
    fn model_batch_reader(&self) -> Option<Box<BatchReader<'_>>> {
        if self.remote.is_empty() {
            return None;
        }
        let start = SystemTime::now();
        let until = Instant::now() + Duration::from_secs(30);
        Some(Box::new(move |calls| self.read_round(calls, start, until)))
    }
    fn begin_request(&self) -> Option<Box<dyn Provider + '_>> {
        Some(Box::new(self.evaluation(
            SystemTime::now(),
            Instant::now() + Duration::from_secs(30),
            None,
        )))
    }
    fn call(&self, c: &Call) -> Result<V> {
        self.invoke(
            c,
            None,
            Instant::now() + Duration::from_secs(30),
            false,
            None,
        )
    }
}

#[cfg(test)]
mod tests;
