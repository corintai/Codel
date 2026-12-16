//! Codel's optional standard Provider. Bindings are trusted deployment input,
//! deliberately separate from the compiled policy and replay tape.
mod evidence;
mod freshness;
mod local;
mod managed_list;
pub use managed_list::ManagedList;
mod registry;
mod state;
pub use codel_connectors::{config_env_key, resolve_config_value, QueryTrace};
use codel_connectors::{invalid, stale, Endpoint, Request, Source};
use codel_engine::{BatchReader, Call, Provider, StaticList};
use codel_lang::{err, json, Error, Program, Result, V};
pub use freshness::Proofs;
pub use registry::Capability;
use registry::{Registry, Route};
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
#[derive(serde::Serialize, Deserialize)]
pub struct RuntimeRecord {
    #[serde(flatten)]
    pub record: codel_engine::Record,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<V>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub feature_freshness: Map<V>,
}
impl From<codel_engine::Record> for RuntimeRecord {
    fn from(record: codel_engine::Record) -> Self {
        Self {
            record,
            feature_freshness: Map::new(),
            evidence: Vec::new(),
        }
    }
}

enum ModelBinding {
    Http(Box<codel_inference::HttpConfig>),
    Local(Box<codel_inference::Model>),
}

#[derive(Default, Deserialize)]
#[serde(try_from = "registry::Bindings")]
pub struct RuntimeConfig {
    registry: Registry,
    services: Map<Endpoint>,
    providers: Map<Endpoint>,
    lists: Map<StaticList>,
    list_files: Map<local::FileList>,
    models: Map<ModelBinding>,
    graphs: Map<local::Graph>,
    states: Map<state::Store>,
    freshness: Map<freshness::Freshness>,
    sources: Map<codel_connectors::SourceConfig>,
    /// Provided by the embedding application only, never read from policy or binding files.
    pub headers: Map<String>,
    pub state_namespace: String,
}

#[derive(Default)]
pub struct Runtime {
    config: RuntimeConfig,
    sources: Map<Source>,
    models: Map<codel_inference::Model>,
    remote: Map<codel_inference::HttpModel>,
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
impl RuntimeConfig {
    /// Inspect the query adapter of a SQL or KV provider before opening it.
    pub fn source(&self, name: &str) -> Option<&codel_connectors::SourceConfig> {
        self.sources.get(name)
    }

    fn read(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).map_err(|_| err("E_BINDING", "cannot read bindings file"))?;
        if !matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("yaml" | "yml")
        ) {
            return Self::parse_json(&bytes);
        }
        Self::from_value(&Self::decode_yaml(&bytes)?)
    }
    fn decode_yaml(bytes: &[u8]) -> Result<V> {
        // Use the policy decoder's restricted YAML syntax, without importing
        // bindings into the policy graph or accepting multiple documents.
        let src = std::str::from_utf8(bytes).map_err(|_| invalid())?;
        let mut docs =
            codel_compiler::decode(src).map_err(|_| err("E_BINDING", "invalid bindings YAML"))?;
        if docs.len() != 1 || !docs[0].is_object() {
            return Err(err("E_BINDING", "expected one bindings mapping"));
        }
        Ok(docs.remove(0))
    }
    fn from_value(value: &V) -> Result<Self> {
        registry::Bindings::deserialize(value)
            .map_err(|_| invalid())?
            .try_into()
    }
    fn parse_json(data: &[u8]) -> Result<Self> {
        serde_json::from_slice::<registry::Bindings>(data)
            .map_err(|e| {
                err(
                    "E_BINDING",
                    format!(
                        "invalid bindings at line {} column {}",
                        e.line(),
                        e.column()
                    ),
                )
            })?
            .try_into()
    }
}
/// Host metadata. This is never deserialized from a repository.
#[derive(Default)]
pub struct RuntimeContext {
    pub headers: BTreeMap<String, String>,
    pub state_namespace: String,
}

#[derive(Clone, Copy)]
struct Evaluation<'a> {
    start: SystemTime,
    until: Instant,
    proofs: Option<&'a Proofs>,
    trace: Option<&'a QueryTrace>,
}

impl Runtime {
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with(path, |_| Ok(()))
    }
    /// Configure host constraints before opening connections or preparing queries.
    pub fn load_with(
        path: &Path,
        configure: impl FnOnce(&mut RuntimeConfig) -> Result<()>,
    ) -> Result<Self> {
        let mut config = RuntimeConfig::read(path)?;
        configure(&mut config)?;
        Self::prepare(config, path.parent().unwrap_or(Path::new(".")))
    }
    /// Validate the typed configuration and its host authorization view together.
    /// The view indexes the source provider list by ID under `providers`,
    /// with environment references still unresolved.
    /// The callback runs before any connector is prepared, even for an absent file.
    pub fn from_repository(
        base: &Path,
        document: Option<&str>,
        validate: impl FnOnce(&RuntimeConfig, Option<&V>) -> Result<RuntimeContext>,
    ) -> Result<Self> {
        let decoded = document
            .map(|text| RuntimeConfig::decode_yaml(text.as_bytes()))
            .transpose()?;
        let (mut config, host_document) = match decoded {
            Some(value) => {
                let bindings = registry::Bindings::deserialize(&value).map_err(|_| invalid())?;
                let view = bindings.host_document(value);
                (RuntimeConfig::try_from(bindings)?, Some(view))
            }
            None => (RuntimeConfig::default(), None),
        };
        let context = validate(&config, host_document.as_ref())?;
        config.headers = context.headers;
        config.state_namespace = context.state_namespace;
        let mut runtime = Self::prepare(config, base)?;
        for source in runtime.sources.values_mut() {
            source.require_prepared();
        }
        Ok(runtime)
    }
    pub fn from_json(data: &[u8], base: &Path) -> Result<Self> {
        Self::prepare(RuntimeConfig::parse_json(data)?, base)
    }
    fn prepare(mut config: RuntimeConfig, base: &Path) -> Result<Self> {
        for ep in config
            .providers
            .values_mut()
            .chain(config.services.values_mut())
        {
            ep.prepare()?;
        }
        for rule in config.freshness.values() {
            rule.check()?;
        }
        for graph in config.graphs.values_mut() {
            graph.prepare()?;
        }
        for list in config.list_files.values_mut() {
            list.path = base.join(resolve_config_value(
                list.path.to_str().ok_or_else(invalid)?,
            )?);
        }
        for state in config.states.values_mut() {
            state.prepare(base)?;
        }
        let mut sources = Map::new();
        if !config.sources.is_empty() {
            let _entered = executor()?.enter();
            for (name, cfg) in std::mem::take(&mut config.sources) {
                sources.insert(name, Source::open(cfg)?);
            }
        }
        let mut remote = Map::new();
        let mut models = Map::new();
        for (name, binding) in std::mem::take(&mut config.models) {
            match binding {
                ModelBinding::Http(mut cfg) => {
                    cfg.endpoint = resolve_config_value(&cfg.endpoint)?;
                    remote.insert(name, cfg.open(base, &config.headers)?);
                }
                ModelBinding::Local(mut model) => {
                    model.artifact =
                        resolve_config_value(model.artifact.to_str().ok_or_else(invalid)?)?.into();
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
        self.config.registry.register(name, None)?;
        self.custom.insert(name.to_owned(), provider);
        Ok(())
    }

    /// Restrict a host implementation to the operations it implements.
    pub fn register_with_capabilities(
        &mut self,
        name: &str,
        provider: std::sync::Arc<dyn Provider>,
        allowed: &[Capability],
    ) -> Result<()> {
        self.config.registry.register(name, Some(allowed))?;
        self.custom.insert(name.to_owned(), provider);
        Ok(())
    }
    pub fn check(&self, p: &Program, required: &BTreeMap<(String, String), bool>) -> Result<()> {
        let cfg = &self.config;
        for id in cfg.freshness.keys() {
            if !p.get("feature", id).is_ok_and(|d| {
                d["enabled"] != false && d["type"] != "EXPRESSION" && d["provider"].is_string()
            }) {
                return Err(err(
                    "E_BINDING",
                    format!("invalid freshness binding for {id}"),
                ));
            }
        }
        let mut activate = std::collections::BTreeSet::new();
        let mut services = std::collections::BTreeSet::new();
        for ((kind, id), write) in required {
            let d = p.get(kind, id)?;
            let op = match kind.as_str() {
                "feature" if d["enabled"] == false || d["type"] == "EXPRESSION" => continue,
                "feature" if d["type"] == "LOOKUP" => "lookup",
                _ => kind.as_str(),
            };
            let name = d["provider"].as_str().ok_or_else(invalid)?;
            let route = cfg.registry.resolve(name, op, id, d, *write)?;
            if op == "service" {
                services.insert(id.as_str());
            }
            match route {
                Route::Custom => continue,
                Route::Sql | Route::Redis => self.sources.get(name).ok_or_else(invalid)?.prepare(
                    op,
                    id,
                    d,
                    op != "list" && cfg.freshness.contains_key(id),
                    p.queries.get(id),
                )?,
                Route::StaticList => {
                    if d["reload_interval"].as_u64().unwrap_or(0) > 0 {
                        return Err(err("E_BINDING", "static list cannot refresh"));
                    }
                    cfg.lists[name].validate_mode(local::mode(d))?;
                }
                Route::File => {
                    cfg.list_files[name].lookup(id, d, None)?;
                }
                Route::Graph => cfg.graphs[name].check(d)?,
                Route::LocalModel => self.models[name].check(d)?,
                Route::RemoteModel => {
                    let model = &self.remote[name];
                    model.check(d)?;
                    let mut types = Map::new();
                    for (param, path) in codel_lang::pairs(&d["params"]) {
                        let parts: Vec<_> = codel_lang::text(path).split('.').collect();
                        let ty = match parts.as_slice() {
                            ["facts", tail @ ..] => {
                                tail.iter().fold(&p.input, |v, key| &v["fields"][*key])["type"]
                                    .as_str()
                            }
                            ["model", upstream, field] => {
                                p.get("model", upstream)?["fields"][*field].as_str()
                            }
                            ["feature", id] => match p.get("feature", id)?["type"].as_str() {
                                Some("AGGREGATION" | "TEMPORAL") => Some("NUMBER"),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(ty) = ty {
                            types.insert(param.clone(), ty.to_owned());
                        }
                    }
                    model.check_inputs(&types)?;
                    activate.insert(name);
                }
                Route::State => {}
                Route::Service | Route::Http => {
                    let endpoints = if route == Route::Service {
                        &cfg.services
                    } else {
                        &cfg.providers
                    };
                    let endpoint = endpoints.get(name).ok_or_else(|| {
                        err("E_BINDING", format!("missing {kind} binding {name}"))
                    })?;
                    endpoint.check(op, d, name)?;
                }
            }
        }
        // Check only referenced operations, including every parallel member.
        for (_, pipeline) in p.all("pipeline") {
            for step in codel_lang::items(&pipeline["step"])
                .iter()
                .flat_map(|s| std::iter::once(s).chain(codel_lang::items(&s["parallel"])))
            {
                if step.get("service").is_none() {
                    continue;
                }
                let (id, operation) = codel_lang::service_target(step)?;
                if !services.contains(id) {
                    continue;
                }
                let service = p.get("service", id)?;
                let name = service["provider"].as_str().ok_or_else(invalid)?;
                cfg.registry
                    .service(name, operation, &service["operations"][operation])?;
            }
        }
        // Only contact model services once all static checks pass.
        let until = Instant::now() + Duration::from_secs(30);
        for name in activate {
            wait(until, self.remote[name].activate(until))?;
        }
        Ok(())
    }
    pub fn cache_stats(&self) -> Map<V> {
        self.sources
            .iter()
            .map(|(name, source)| (name.clone(), source.cache_stats()))
            .collect()
    }
    pub fn clear_cache(&self) -> Result<()> {
        for source in self.sources.values() {
            source.clear_cache()?;
        }
        Ok(())
    }
    /// Release a built-in receipt only after the durable host has finalized its
    /// journal and will never resubmit this transaction ID.
    pub fn forget_receipt(&self, name: &str, transaction: &str) -> Result<()> {
        if let Some(store) = self.config.states.get(name) {
            store.forget(
                &json!([self.config.state_namespace, name]).to_string(),
                transaction,
            )?;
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
        let evaluation = Evaluation {
            start: SystemTime::now(),
            until,
            proofs,
            trace: None,
        };
        self.dispatch(c, transaction, status, evaluation)
    }
    /// Hosts may capture the live request clock before admission or journaling.
    pub fn evaluation<'a>(
        &'a self,
        start: SystemTime,
        until: Instant,
        proofs: Option<&'a Proofs>,
    ) -> impl Provider + 'a {
        self.evaluation_with_trace(start, until, proofs, None)
    }
    pub fn evaluation_with_trace<'a>(
        &'a self,
        start: SystemTime,
        until: Instant,
        proofs: Option<&'a Proofs>,
        trace: Option<&'a QueryTrace>,
    ) -> impl Provider + 'a {
        let evaluation = Evaluation {
            start,
            until,
            proofs,
            trace,
        };
        move |c: &Call| self.dispatch(c, None, false, evaluation)
    }
    /// Only group calls that have already been reached by the engine. Rows can
    /// take different branches and their positions must survive every round.
    fn read_round(&self, calls: &[Call], start: SystemTime, until: Instant) -> Vec<Result<V>> {
        let evaluation = Evaluation {
            start,
            until,
            proofs: None,
            trace: None,
        };
        let mut results = vec![Err(invalid()); calls.len()];
        let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, c) in calls.iter().enumerate() {
            if c.kind == "model" && self.remote.contains_key(&c.binding) {
                match self
                    .config
                    .registry
                    .authorize(c)
                    .and_then(|_| self.remote[&c.binding].check(&c.declaration))
                {
                    Ok(()) => groups.entry(&c.binding).or_default().push(i),
                    Err(e) => results[i] = Err(e),
                }
            } else if c.kind != "commit" && (c.kind != "service" || c.args["method"] == "GET") {
                results[i] = self.dispatch(c, None, false, evaluation);
            }
        }
        for (name, indices) in groups {
            for chunk in indices.chunks(128) {
                let rows: Vec<_> = chunk.iter().map(|&i| &calls[i].args).collect();
                let replies = if Instant::now() >= until {
                    Err(err("E_EXECUTION_LIMIT", "decision deadline"))
                } else {
                    self.config.registry.admit(name).and_then(|_permit| {
                        wait(until, self.remote[name].predict_batch(&rows, until))
                    })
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
        status: bool,
        evaluation: Evaluation<'_>,
    ) -> Result<V> {
        let Evaluation {
            start,
            until,
            proofs,
            trace,
        } = evaluation;
        if Instant::now() >= until {
            return Err(err("E_EXECUTION_LIMIT", "decision deadline"));
        }
        if status && (c.kind != "commit" || transaction.is_none()) {
            return Err(invalid());
        }
        let name = &c.binding;
        let cfg = &self.config;
        let route = cfg.registry.authorize(c)?;
        let _permit = cfg.registry.admit(name)?;
        match route {
            Route::StaticList => {
                if c.declaration["reload_interval"].as_u64().unwrap_or(0) > 0 {
                    return Err(invalid());
                }
                return cfg.lists[name]
                    .matches(local::mode(&c.declaration), &c.args)
                    .map(V::Bool);
            }
            Route::File => {
                return cfg.list_files[name]
                    .lookup(&c.id, &c.declaration, Some(&c.args))
                    .map(V::Bool)
            }
            Route::Graph => return cfg.graphs[name].traverse(c),
            Route::State => {
                let scope = json!([self.config.state_namespace, name]).to_string();
                return cfg.states[name].run(&scope, c, transaction, status, until);
            }
            Route::LocalModel => {
                return wait(until, self.models[name].predict(&c.declaration, &c.args))
            }
            Route::RemoteModel => {
                let model = &self.remote[name];
                model.check(&c.declaration)?;
                return wait(until, model.predict(&c.args, until));
            }
            _ => {}
        }
        let rule = cfg
            .freshness
            .get(&c.id)
            .filter(|_| matches!(c.kind.as_str(), "feature" | "lookup"));
        let strict = rule.is_some();
        if route == Route::Custom {
            let provider = &self.custom[name];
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
        let response = if matches!(route, Route::Sql | Route::Redis) {
            let source = self.sources.get(name).ok_or_else(invalid)?;
            wait(until, source.read(c, strict, start, trace)).map(|v| v.to_string().into_bytes())
        } else {
            let endpoints = if route == Route::Service {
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
            ep.check(&c.kind, &c.declaration, name)?;
            let tx = (c.kind == "commit" && transaction.is_none())
                .then(|| uuid::Uuid::new_v4().to_string());
            wait(
                until,
                ep.send(Request {
                    call: c,
                    headers: &self.config.headers,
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
