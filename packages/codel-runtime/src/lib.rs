//! Codel's optional standard Provider. Resource configuration is trusted deployment input,
//! deliberately separate from the compiled policy and replay tape.
mod actions;
pub use actions::CommittedDeliveries;
mod evidence;
mod freshness;
mod home;
pub use home::RuntimeHome;
mod local;
mod managed_list;
pub use managed_list::ManagedList;
mod registry;
mod routing;
mod state;
pub use codel_connectors::{config_env_key, resolve_config_value, QueryTrace};
use codel_connectors::{files, invalid, stale, Endpoint, EvaluationScans, Request, Source};
use codel_engine::{BatchReader, Call, Provider, StaticList};
use codel_lang::{err, json, Error, Program, Result, V};
pub use freshness::Proofs;
pub use registry::{Capability, ResourceCatalog};
use registry::{Registry, Route};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

pub const CONNECTORS: &[(&str, bool)] = &[
    ("kafka", cfg!(feature = "kafka")),
    ("rabbitmq", cfg!(feature = "rabbitmq")),
];

pub fn connector_capabilities() -> V {
    let mut enabled = vec![];
    let mut disabled = vec![];
    for &(name, active) in codel_connectors::CONNECTORS
        .iter()
        .chain(CONNECTORS)
        .chain(codel_inference::CONNECTORS)
    {
        if active {
            enabled.push(name);
        } else {
            disabled.push(name);
        }
    }
    json!({"builtin":["sqlite","http","file-https","model-http","action-http"],"enabled":enabled,"disabled":disabled})
}

type Map<T> = BTreeMap<String, T>;
fn check_state_value(contract: &V, value: &V) -> Result<()> {
    if !codel_lang::items(&contract["value_types"])
        .iter()
        .any(|ty| codel_lang::matches_type(value, codel_lang::text(ty)))
    {
        return Err(err("E_PROVIDER", "invalid stored State type"));
    }
    Ok(())
}

// Raw connector probes may lack a policy declaration. Compiled calls always
// carry the immutable logical asset, even after binding is resolved privately.
fn logical(c: &Call) -> &str {
    c.declaration["from"].as_str().unwrap_or(&c.id)
}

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

/// Trusted resource configuration decoded without opening connectors.
/// Activation and live SQL checks are explicit.
#[derive(Default, Deserialize)]
#[serde(try_from = "registry::ResourceDocument")]
pub struct ResourceConfig {
    registry: Registry,
    contracts: Map<V>,
    resources: Map<routing::Resource>,
    deliveries: Map<Vec<String>>,
    actions: Map<actions::DeliveryProvider>,
    /// Trusted host grants by logical destination. Standalone callers trust their supplied resources.
    pub action_grants: Option<BTreeMap<String, std::collections::BTreeSet<String>>>,
    providers: Map<Endpoint>,
    lists: Map<StaticList>,
    list_files: Map<local::FileList>,
    models: Map<codel_inference::Model>,
    remote: Map<codel_inference::HttpConfig>,
    graphs: Map<local::Graph>,
    neo4j: Map<codel_connectors::Neo4j>,
    states: Map<state::Store>,
    freshness: Map<freshness::Freshness>,
    sources: Map<codel_connectors::SourceConfig>,
    /// Provided by the embedding application only, never read from policy or resource files.
    pub headers: Map<String>,
    pub state_namespace: String,
}

#[derive(Default)]
pub struct Runtime {
    // Keep only the latest projection. A runtime can serve many revisions.
    bound: Mutex<Option<Arc<Program>>>,
    config: ResourceConfig,
    sources: Map<Source>,
    models: Map<codel_inference::Model>,
    unavailable_models: Map<Error>,
    // Keep immutable remote snapshots available for a worker restart.
    _snapshots: Vec<tempfile::NamedTempFile>,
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
impl ResourceConfig {
    /// Check only SQL query adapters, without activating a policy or unrelated providers.
    /// Every selected provider must resolve its URL and pass the live check.
    pub fn check_sql_schema(&self, provider: Option<&str>) -> Result<V> {
        let mut checked = Vec::new();
        let mut unverified = Vec::new();
        for (id, source) in &self.sources {
            if provider.is_some_and(|p| p != id) || !source.has_sql_entities() {
                continue;
            }
            let until = Instant::now() + source.schema_timeout();
            let fields = wait(until, source.check_schema(&self.contracts)).map_err(|e| {
                let e = if e.code == "E_EXECUTION_LIMIT" {
                    err("E_PROVIDER", "SQL schema check timed out")
                } else {
                    e
                };
                e.stage("catalog check").at(id, "")
            })?;
            unverified.extend(fields.into_iter().map(|field| format!("{id}.{field}")));
            checked.push(id);
        }
        if let Some(id) = provider.filter(|_| checked.is_empty()) {
            return Err(err(
                "E_BINDING",
                "expected a SQL provider with feature_sources or lists",
            )
            .stage("catalog check")
            .at(id, ""));
        }
        Ok(json!({"checked":checked, "unverified":unverified}))
    }

    pub fn from_yaml(bytes: &[u8]) -> Result<Self> {
        Self::from_value(&Self::decode_yaml(bytes)?)
    }

    /// Inspect the query adapter of a SQL or KV provider before opening it.
    pub fn source(&self, name: &str) -> Option<&codel_connectors::SourceConfig> {
        self.sources.get(name)
    }

    /// Decode operator input without reading environment variables or activating adapters.
    pub fn from_file(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).map_err(|_| err("E_BINDING", "cannot read resource file"))?;
        if !path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"))
        {
            return Self::from_json(&bytes);
        }
        Self::from_yaml(&bytes)
    }
    /// Decode one restricted YAML document for a host-managed snapshot.
    pub fn decode_yaml(bytes: &[u8]) -> Result<V> {
        // Use the policy decoder's restricted YAML syntax, without importing
        // resource configuration into the policy graph or accepting multiple documents.
        let src = std::str::from_utf8(bytes).map_err(|_| invalid())?;
        let mut docs =
            codel_compiler::decode(src).map_err(|_| err("E_BINDING", "invalid resource YAML"))?;
        if docs.len() != 1 || !docs[0].is_object() {
            return Err(err("E_BINDING", "expected one resource mapping"));
        }
        Ok(docs.remove(0))
    }
    pub fn from_value(value: &V) -> Result<Self> {
        if !value.is_object() {
            return Err(invalid());
        }
        registry::ResourceDocument::deserialize(value)
            .map_err(|_| invalid())?
            .try_into()
    }
    pub fn from_json(data: &[u8]) -> Result<Self> {
        if data.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err(invalid());
        }
        codel_lang::strict_json::<registry::ResourceDocument>(data)
            .map_err(|e| {
                err(
                    "E_BINDING",
                    format!(
                        "invalid resource configuration at line {} column {}",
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
    /// Logical Action destination to provider IDs for this deployment. Empty denies dispatch.
    pub action_grants: BTreeMap<String, std::collections::BTreeSet<String>>,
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

// A host may reuse the same clock/trace provider for multiple decisions.
// Only begin_request owns scans, including on nested batch providers.
struct BoundEvaluation<'a> {
    runtime: &'a Runtime,
    context: Evaluation<'a>,
    scans: Option<EvaluationScans>,
}
impl Provider for BoundEvaluation<'_> {
    fn prepare_call(&self, c: &Call) -> Result<()> {
        self.runtime.prepare_call(c)
    }
    fn parallel_timed(&self, calls: &[Call], durations: &mut [Option<u64>]) -> Vec<Result<V>> {
        codel_engine::parallel_calls(self, calls, Some(durations))
    }
    fn bound_program(&self, p: &Program) -> Result<Option<Arc<Program>>> {
        self.runtime.bound_program(p)
    }
    fn action_parameter_type(&self, to: &str, key: &str) -> Option<&str> {
        self.runtime.action_parameter_type(to, key)
    }
    fn validate_action(&self, to: &str, intent: &V) -> Result<()> {
        self.runtime.validate_action(to, intent)
    }
    fn call(&self, c: &Call) -> Result<V> {
        if matches!(c.kind.as_str(), "service" | "commit") {
            if let Some(scans) = &self.scans {
                scans.clear();
            }
        }
        self.runtime
            .dispatch(c, None, false, self.context, self.scans.as_ref())
    }
    fn begin_request(&self) -> Option<Box<dyn Provider + '_>> {
        Some(Box::new(BoundEvaluation {
            runtime: self.runtime,
            context: self.context,
            scans: Some(EvaluationScans::default()),
        }))
    }
}

impl Runtime {
    /// Activate a trusted, previously decoded resource configuration. Only file adapters need a base.
    pub fn from_resources(config: ResourceConfig, base: &Path) -> Result<Self> {
        Self::prepare(config, base)
    }

    /// Export effective logical capabilities without exposing connector settings.
    pub fn catalog(&self) -> ResourceCatalog {
        self.config.catalog()
    }

    /// Install only the parameter types required to evaluate a validated
    /// policy. A preview can have a private signature but no delivery grant.
    pub fn bind_action_types(&self, program: &mut Program) {
        for decl in program
            .resources
            .get_mut("action")
            .into_iter()
            .flat_map(|d| d.values_mut())
        {
            let Some(to) = decl["to"].as_str() else {
                continue;
            };
            if self.config.deliveries.contains_key(to) {
                ResourceCatalog::project_declaration("action", decl, &self.config.contracts[to]);
            }
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with(path, |_| Ok(()))
    }
    /// Configure host constraints before opening connections or preparing queries.
    pub fn load_with(
        path: &Path,
        configure: impl FnOnce(&mut ResourceConfig) -> Result<()>,
    ) -> Result<Self> {
        let mut config = ResourceConfig::from_file(path)?;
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
        validate: impl FnOnce(&ResourceConfig, Option<&V>) -> Result<RuntimeContext>,
    ) -> Result<Self> {
        let decoded = document
            .map(|text| ResourceConfig::decode_yaml(text.as_bytes()))
            .transpose()?;
        Self::from_value_with(base, decoded, |config, view| validate(config, view))
    }

    /// Accept a database JSON object directly. The host can narrow capabilities and
    /// check unresolved references before any environment or connector access.
    pub fn from_value_with(
        base: &Path,
        document: Option<V>,
        validate: impl FnOnce(&mut ResourceConfig, Option<&V>) -> Result<RuntimeContext>,
    ) -> Result<Self> {
        let (mut config, host_document) = match document {
            Some(value) => {
                if !value.is_object() {
                    return Err(invalid());
                }
                let document =
                    registry::ResourceDocument::deserialize(&value).map_err(|_| invalid())?;
                let resources = document.index()?;
                let view = resources.host_document();
                (ResourceConfig::try_from(resources)?, Some(view))
            }
            None => (ResourceConfig::default(), None),
        };
        let context = validate(&mut config, host_document.as_ref())?;
        config.action_grants = Some(context.action_grants);
        config.headers = context.headers;
        config.state_namespace = context.state_namespace;
        let mut runtime = Self::prepare(config, base)?;
        for source in runtime.sources.values_mut() {
            source.require_prepared();
        }
        Ok(runtime)
    }
    pub fn from_json(data: &[u8], base: &Path) -> Result<Self> {
        Self::prepare(ResourceConfig::from_json(data)?, base)
    }
    fn prepare(mut config: ResourceConfig, base: &Path) -> Result<Self> {
        for (name, provider) in &config.actions {
            if !config.providers.contains_key(name) {
                provider.validate()?;
            }
        }
        for (name, ep) in &mut config.providers {
            ep.prepare(config.actions.contains_key(name))?;
        }
        for graph in config.graphs.values_mut() {
            graph.prepare()?;
        }
        for list in config.list_files.values_mut() {
            list.prepare(base)?;
        }
        for state in config.states.values_mut() {
            state.prepare(base)?;
        }
        let mut sources = Map::new();
        for (name, cfg) in std::mem::take(&mut config.sources) {
            sources.insert(name, Source::open(cfg)?);
        }
        let mut remote = Map::new();
        let mut models = Map::new();
        let mut unavailable_models = Map::new();
        let mut snapshots = Vec::new();
        for (name, mut cfg) in std::mem::take(&mut config.remote) {
            cfg.endpoint = resolve_config_value(&cfg.endpoint)?;
            remote.insert(name, cfg.open(base, &config.headers)?);
        }
        for (name, mut model) in std::mem::take(&mut config.models) {
            if let Err(e) = model
                .check_connector()
                .and_then(|_| files::check_connector(&model.artifact))
            {
                unavailable_models.insert(name, e);
                continue;
            }
            let path = files::Location::resolve(base, &model.artifact)?;
            model.artifact = match path {
                files::Location::Local(path) => path,
                remote => {
                    let file = wait(Instant::now() + Duration::from_secs(30), remote.snapshot())?;
                    let path = file.path().to_owned();
                    snapshots.push(file);
                    path
                }
            };
            model.prepare(Path::new(""))?;
            wait(Instant::now() + Duration::from_secs(30), model.warm())?;
            models.insert(name, model);
        }
        Ok(Self {
            config,
            models,
            unavailable_models,
            _snapshots: snapshots,
            remote,
            sources,
            ..Self::default()
        })
    }
    /// Add an application provider alongside the standard resources without shadowing one.
    pub fn register(&mut self, name: &str, provider: std::sync::Arc<dyn Provider>) -> Result<()> {
        if self.config.actions.contains_key(name) {
            return Err(invalid());
        }
        self.config.registry.register(name, None)?;
        *self.bound.get_mut().expect("exclusive runtime") = None;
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
        if self.config.actions.contains_key(name) {
            return Err(invalid());
        }
        self.config.registry.register(name, Some(allowed))?;
        *self.bound.get_mut().expect("exclusive runtime") = None;
        self.custom.insert(name.to_owned(), provider);
        Ok(())
    }
    fn local_model(&self, asset: &str) -> Result<&codel_inference::Model> {
        if let Some(e) = self.unavailable_models.get(asset) {
            return Err(e.clone());
        }
        self.models.get(asset).ok_or_else(invalid)
    }

    pub fn check(&self, p: &Program, required: &BTreeMap<(String, String), bool>) -> Result<()> {
        // A registry shared across pipelines has no selected request yet.
        // Keep checking its full contract. Missing transports are checked on
        // the actual call, or at preflight when a specific pipeline is known.
        self.check_routes(p, required, p.all("pipeline").nth(1).is_some())
    }

    pub fn check_selected(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
    ) -> Result<()> {
        self.check_routes(p, required, false)
    }

    fn check_routes(
        &self,
        p: &Program,
        required: &BTreeMap<(String, String), bool>,
        defer_missing: bool,
    ) -> Result<()> {
        let cfg = &self.config;
        if !cfg.contracts.is_empty() {
            cfg.catalog().validate_for(p, required, Some(cfg))?;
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
            let asset = codel_lang::text(&d["from"]);
            let name = cfg.provider_for(kind, asset);
            let mut list;
            let d = if op == "list" {
                list = d.clone();
                cfg.list_settings(asset, &mut list);
                &list
            } else {
                d
            };
            let route = cfg.registry.resolve(name, op, asset, d, *write)?;
            if op == "service" {
                services.insert(id.as_str());
            }
            match route {
                Route::Custom => continue,
                Route::Delivery => return Err(invalid()),
                Route::Sql | Route::Redis => {
                    let source = self.sources.get(name).ok_or_else(invalid)?;
                    if !defer_missing {
                        source.check_connector()?;
                    }
                    source.prepare(
                        op,
                        id,
                        d,
                        op != "list" && cfg.freshness.contains_key(asset),
                        p.queries.get(id),
                    )?;
                }
                Route::StaticList => {
                    if d["reload_interval"].as_u64().unwrap_or(0) > 0 {
                        return Err(err("E_BINDING", "static list cannot refresh"));
                    }
                    cfg.lists[name].validate_mode(local::mode(d))?;
                }
                Route::File => {
                    if defer_missing && cfg.list_files[name].check_connector().is_err() {
                        continue;
                    }
                    cfg.list_files[name].lookup(
                        asset,
                        d,
                        None,
                        Instant::now() + Duration::from_secs(30),
                    )?;
                }
                Route::Graph => cfg.graphs[name].check(&cfg.contracts[asset])?,
                Route::Neo4j | Route::State if defer_missing => continue,
                Route::LocalModel
                    if defer_missing && self.unavailable_models.contains_key(asset) =>
                {
                    continue
                }
                Route::Neo4j => codel_connectors::require("neo4j")?,
                Route::LocalModel => self
                    .local_model(asset)?
                    .check(&cfg.model_signature(asset)?)?,
                Route::RemoteModel => {
                    self.remote[name].check(&cfg.model_signature(asset)?)?;
                    activate.insert(name);
                }
                Route::State => cfg.states[name].check_connector()?,
                Route::Service | Route::Http => {
                    let endpoints = &cfg.providers;
                    let endpoint = endpoints.get(name).ok_or_else(|| {
                        err("E_BINDING", format!("missing {kind} binding {name}"))
                    })?;
                    endpoint.check(name)?;
                }
            }
        }
        // Check only referenced operations, including every parallel member.
        for (step, parallel) in p.service_calls() {
            let (id, operation) = codel_lang::service_target(step)?;
            if !services.contains(id) {
                continue;
            }
            let name = cfg.provider_for("service", id);
            if self.custom.contains_key(name) {
                if parallel {
                    return Err(err(
                        "E_BINDING",
                        format!("missing read-only contract for {id}.{operation}"),
                    ));
                }
                continue;
            }
            let op = cfg.operation(id, operation)?;
            op.check(parallel)?;
            let mut dummy = json!({});
            for (k, _) in codel_lang::pairs(&step["params"]) {
                dummy[k] = json!(1);
            }
            op.args(operation, &dummy)?;
            cfg.registry
                .service(name, operation, &json!({"method":op.method,"path":op.path}))?;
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
            self.config.providers.get(name)?.address().ok()?.to_owned()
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
        self.dispatch(c, transaction, status, evaluation, None)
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
        BoundEvaluation {
            runtime: self,
            context: evaluation,
            scans: None,
        }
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
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, c) in calls.iter().enumerate() {
            let mut physical;
            let c = if c.kind == "model" {
                physical = c.clone();
                physical.binding = self.config.provider_for("model", logical(c)).into();
                &physical
            } else {
                c
            };
            if c.kind == "model" && self.remote.contains_key(&c.binding) {
                match self
                    .config
                    .registry
                    .authorize(c)
                    .and_then(|_| self.config.check_arguments(c))
                    .and_then(|_| {
                        self.remote[&c.binding].check(&self.config.model_signature(logical(c))?)
                    }) {
                    Ok(()) => groups.entry(c.binding.clone()).or_default().push(i),
                    Err(e) => results[i] = Err(e),
                }
            } else if c.kind != "commit"
                && (c.kind != "service"
                    || c.declaration["operations"][codel_lang::text(&c.args["operation"])]
                        ["parallel"]
                        == true)
            {
                results[i] = self.dispatch(c, None, false, evaluation, None);
            }
        }
        for (name, indices) in groups {
            for chunk in indices.chunks(128) {
                let rows: Vec<_> = chunk.iter().map(|&i| &calls[i].args).collect();
                let replies = if Instant::now() >= until {
                    Err(err("E_EXECUTION_LIMIT", "decision deadline"))
                } else {
                    self.config.registry.admit(&name).and_then(|_permit| {
                        wait(until, self.remote[&name].predict_batch(&rows, until))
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
    fn query_input_type(&self, c: &Call) -> Option<&str> {
        if c.declaration["method"] == "COUNT" {
            return None;
        }
        let field = c.declaration["field"].as_str()?;
        self.config
            .resource("feature", logical(c))?
            .output
            .fields
            .get(field)
            .map(|ty| ty.kind.as_str())
    }

    fn dispatch(
        &self,
        c: &Call,
        transaction: Option<&str>,
        status: bool,
        evaluation: Evaluation<'_>,
        scans: Option<&EvaluationScans>,
    ) -> Result<V> {
        let mut reply = self.dispatch_inner(c, transaction, status, evaluation, scans)?;
        // A pushed value has already discarded the rows. Retain the logical
        // query contract so a later offline run cannot reinterpret its window.
        if c.kind == "feature" && reply.get("aggregate").is_some() {
            if let Some(source) = self.config.contracts.get(logical(c)) {
                let timestamp = source["timestamp"]
                    .as_str()
                    .ok_or_else(|| err("E_BINDING", "missing source timestamp"))?;
                if reply.get("timestamp").is_some_and(|t| t != timestamp) {
                    return Err(err("E_BINDING", "aggregate timestamp differs from binding"));
                }
                reply["timestamp"] = json!(timestamp);
                if let Some(input) = self.query_input_type(c) {
                    if reply.get("input_type").is_some_and(|t| t != input) {
                        return Err(err("E_BINDING", "aggregate input differs from binding"));
                    }
                    reply["input_type"] = json!(input);
                }
            }
        }
        Ok(reply)
    }
    fn dispatch_inner(
        &self,
        c: &Call,
        transaction: Option<&str>,
        status: bool,
        evaluation: Evaluation<'_>,
        scans: Option<&EvaluationScans>,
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
        let cfg = &self.config;
        let mut resolved;
        let c = if c.kind == "commit" {
            resolved = self.bind_commit(c)?;
            &resolved
        } else if let Some(route) = cfg.resource(&c.kind, logical(c)) {
            resolved = c.clone();
            resolved.binding = route.provider.clone();
            if c.kind == "list" {
                cfg.list_settings(logical(c), &mut resolved.declaration);
            } else if c.kind == "model" {
                resolved.declaration = cfg.model_signature(logical(c))?;
            } else if c.kind == "graph" {
                let graph = &cfg.contracts[logical(c)];
                let hops = c.declaration["hops"].as_u64().ok_or_else(invalid)?;
                if hops == 0
                    || hops > graph["max_hops"].as_u64().ok_or_else(invalid)?
                    || !codel_lang::matches_type(&c.args, codel_lang::text(&graph["start"]["type"]))
                {
                    return Err(invalid());
                }
                for key in ["relation", "target"] {
                    resolved.declaration[key] = graph[key].clone();
                }
            }
            &resolved
        } else if c.declaration.get("from").is_some() {
            resolved = c.clone();
            let name = cfg.provider_for(&c.kind, logical(c));
            if name.is_empty() {
                return Err(err(
                    if c.kind == "list" {
                        "E_LIST_UNAVAILABLE"
                    } else {
                        "E_BINDING"
                    },
                    format!("unpublished {} asset {}", c.kind, logical(c)),
                ));
            }
            resolved.binding = name.to_owned();
            &resolved
        } else {
            c
        };
        let name = &c.binding;
        cfg.check_arguments(c)?;
        let mut request;
        let operation = if c.kind == "service" && !self.custom.contains_key(name) {
            let id = c.args["operation"].as_str().ok_or_else(invalid)?;
            let op = cfg.operation(logical(c), id)?;
            op.check(c.declaration["operations"][id]["parallel"] == true)?;
            // Grants apply to the trusted template, never to a caller-supplied wire request.
            cfg.registry
                .resolve(name, "service", logical(c), &c.declaration, false)?;
            cfg.registry
                .service(name, id, &json!({"method":op.method,"path":op.path}))?;
            Some((op, id))
        } else {
            None
        };
        let (c, route) = if let Some((op, id)) = operation {
            request = c.clone();
            request.args = op.args(id, &c.args["params"])?;
            (&request, Route::Service)
        } else {
            (c, cfg.registry.authorize(c)?)
        };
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
                    .lookup(logical(c), &c.declaration, Some(&c.args), until)
                    .map(V::Bool)
            }
            Route::Graph => return cfg.graphs[name].traverse(c),
            Route::Neo4j => {
                return wait(
                    until,
                    cfg.neo4j[name].traverse(
                        logical(c),
                        &c.args,
                        c.declaration["hops"].as_u64().ok_or_else(invalid)?,
                    ),
                )
            }
            Route::State => {
                let scope = json!([self.config.state_namespace, name]).to_string();
                let result = cfg.states[name].run(&scope, c, transaction, status, until)?;
                if c.kind == "state" && result["found"] == true {
                    if let Some(contract) = cfg.contracts.get(logical(c)) {
                        check_state_value(contract, &result["value"])?;
                    }
                }
                return Ok(result);
            }
            Route::LocalModel => {
                return wait(
                    until,
                    self.local_model(logical(c))?
                        .predict(&c.declaration, &c.args),
                )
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
            .get(logical(c))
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
            wait(until, source.read_scoped(c, strict, start, trace, scans))
                .map(|v| v.to_string().into_bytes())
        } else {
            let endpoints = &cfg.providers;
            let ep = endpoints.get(name).ok_or_else(|| {
                if c.kind == "list" {
                    err("E_LIST_UNAVAILABLE", "unbound list")
                } else {
                    invalid()
                }
            })?;
            ep.check(name)?;
            let tx = (c.kind == "commit" && transaction.is_none())
                .then(|| uuid::Uuid::new_v4().to_string());
            wait(
                until,
                ep.send(Request {
                    model_path: cfg
                        .resource(&c.kind, logical(c))
                        .and_then(|r| r.path.as_deref()),
                    call: c,
                    headers: &self.config.headers,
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
        let reply = if let Some(rule) = rule {
            rule.extract(&bytes, c, proofs)
        } else {
            let reply: V = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            if c.kind == "list" && reply.is_array() {
                let entries = serde_json::from_value(reply).map_err(|_| invalid())?;
                return StaticList::new(entries)?
                    .matches(local::mode(&c.declaration), &c.args)
                    .map(V::Bool);
            }
            if c.kind == "state" && reply["found"] == true {
                if let Some(contract) = cfg.contracts.get(logical(c)) {
                    check_state_value(contract, &reply["value"])?;
                }
            }
            if c.kind == "model" {
                let contract = cfg.contracts.get(logical(c)).ok_or_else(invalid)?;
                let mut prediction = json!({});
                for (field, def) in codel_lang::pairs(&contract["outputs"]) {
                    if !codel_lang::matches_type(&reply[field], codel_lang::text(&def["type"])) {
                        return Err(err("E_PROVIDER", format!("invalid model output {field}")));
                    }
                    prediction[field] = reply[field].clone();
                }
                return Ok(prediction);
            }
            if let Some((op, id)) = operation {
                let contract = cfg.contracts.get(logical(c)).ok_or_else(invalid)?;
                op.project(reply, &contract["operations"][id]["response"])
            } else {
                Ok(reply)
            }
        }?;
        if c.kind == "lookup" && reply["found"] == true {
            let output = &cfg
                .resource("lookup", logical(c))
                .ok_or_else(invalid)?
                .output;
            let field = codel_lang::lookup_field(&c.id, &c.declaration["lookup"]);
            let ty = output
                .value
                .as_ref()
                .or_else(|| output.fields.get(field))
                .ok_or_else(invalid)?;
            let value = reply.get("value").ok_or_else(invalid)?;
            if !value.is_null() && !codel_lang::matches_type(value, &ty.kind) {
                return Err(err("E_BINDING", format!("lookup expected {}", ty.kind)));
            }
        }
        // Record the binding with row snapshots so replay needs no live Catalog.
        if c.kind == "feature" && reply.is_array() {
            let timestamp = cfg
                .contracts
                .get(logical(c))
                .and_then(|source| source["timestamp"].as_str())
                .ok_or_else(|| err("E_BINDING", "missing source timestamp"))?;
            let mut snapshot = json!({"timestamp":timestamp});
            if let Some(input) = self.query_input_type(c) {
                snapshot["input_type"] = json!(input);
            }
            snapshot["rows"] = reply;
            return Ok(snapshot);
        }
        Ok(reply)
    }
}
impl Provider for Runtime {
    fn prepare_call(&self, c: &Call) -> Result<()> {
        let cfg = &self.config;
        let asset = logical(c);
        let provider = cfg.provider_for(&c.kind, asset);
        cfg.registry
            .resolve(provider, &c.kind, asset, &c.declaration, false)?;
        cfg.check_arguments(c)?;
        if c.kind == "service" && !self.custom.contains_key(provider) {
            // The contract already checked the scalar type. Path and body
            // templates can still reject a particular resolved argument.
            let id = c.args["operation"].as_str().ok_or_else(invalid)?;
            let operation = cfg.operation(asset, id)?;
            operation.check(true)?;
            cfg.registry.service(
                provider,
                id,
                &json!({"method":operation.method,"path":operation.path}),
            )?;
            operation.args(id, &c.args["params"])?;
        }
        Ok(())
    }
    fn bound_program(&self, p: &Program) -> Result<Option<Arc<Program>>> {
        if self.config.contracts.is_empty() || p.catalog_revision.is_some() {
            return Ok(None);
        }
        let mut cache = self.bound.lock().map_err(|_| invalid())?;
        if let Some(bound) = cache.as_ref() {
            if bound.revision == p.revision && bound.input_digest == p.input_digest {
                return Ok(Some(bound.clone()));
            }
        }
        let mut program = self
            .config
            .catalog()
            .project_program(p, Some(&self.config))?;
        self.bind_action_types(&mut program);
        let bound = Arc::new(program);
        *cache = Some(bound.clone());
        Ok(Some(bound))
    }
    fn action_parameter_type(&self, to: &str, key: &str) -> Option<&str> {
        self.config.deliveries.get(to)?;
        self.config.contracts.get(to)?["params"][key]["type"].as_str()
    }
    fn validate_action(&self, to: &str, intent: &V) -> Result<()> {
        if self.config.contracts.contains_key(to) {
            self.config.validate_intent(to, intent)?;
        }
        Ok(())
    }
    fn model_batch_reader(&self) -> Option<Box<BatchReader<'_>>> {
        if self.remote.is_empty() {
            return None;
        }
        let start = SystemTime::now();
        let until = Instant::now() + Duration::from_secs(30);
        Some(Box::new(move |calls| self.read_round(calls, start, until)))
    }
    fn begin_request(&self) -> Option<Box<dyn Provider + '_>> {
        Some(Box::new(BoundEvaluation {
            runtime: self,
            context: Evaluation {
                start: SystemTime::now(),
                until: Instant::now() + Duration::from_secs(30),
                proofs: None,
                trace: None,
            },
            scans: Some(EvaluationScans::default()),
        }))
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
