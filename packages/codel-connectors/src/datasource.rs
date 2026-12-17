mod access;
pub use access::SqlAccess;
mod dialect;
mod sql;
use super::*;
use codel_engine::Call;
use codel_lang::json;
use codel_lang::FeatureQuery;
use serde::Deserialize;
use sql::{Events, Template};
use sqlx::{Column, Row, TypeInfo, ValueRef};
use std::sync::{Arc, RwLock, Weak};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

// Identifiers are operator-supplied, checked again independently of the policy compiler.
fn identifier(s: &str) -> Result<()> {
    if s.is_empty()
        || s.len() > 63
        || s.as_bytes()[0].is_ascii_digit()
        || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid());
    }
    Ok(())
}
fn default_pool() -> u32 {
    4
}
fn default_timeout() -> u64 {
    3000
}
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(skip)]
    pub access: Option<SqlAccess>,
    pub driver: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    optional: bool,
    #[serde(default = "default_pool")]
    pool_size: u32,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
    pub default_schema: Option<String>,
    pub key_prefix: Option<String>,
    #[serde(default)]
    pub scope: BTreeMap<String, V>,
    #[serde(default)]
    pub trace_parameters: bool,
    #[serde(default)]
    entities: BTreeMap<String, Entity>,
    /// Decode JSON strings returned by Redis.
    #[serde(default)]
    json: bool,
}

#[derive(Default, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
struct Entity {
    table: Option<String>,
    columns: BTreeMap<String, sql::Type>,
    // A JSON snapshot or list can be stored in one physical column.
    field: Option<String>,
    json: bool,
    visible_at: Option<String>,
    expires_at: Option<String>,
    watermark: Option<String>,
    source_revision: Option<String>,
    found: Option<String>,
    cache_ttl_seconds: u64,
    append_only: bool,
    available_at: Option<String>,
}

#[derive(Default)]
struct Mapping {
    table: Option<String>,
    events: Option<Events>,
    field: Option<String>,
    keys: Vec<String>,
    key_types: BTreeMap<String, sql::Type>,
    expires_at: Option<String>,
    visible_at: Option<String>,
    watermark: Option<String>,
    source_revision: Option<String>,
    found: Option<String>,
    current: bool,
    cache_ttl_seconds: u64,
    json: bool,
}
impl Config {
    /// Only logical aliases and declared input types. Apply the same physical
    /// table/column grants used by the query planner, without connecting.
    pub fn catalog_datasets(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut datasets = BTreeMap::new();
        if self.driver == "redis" {
            return datasets;
        }
        for (alias, entity) in &self.entities {
            let mut mapping = Mapping {
                table: Some(entity.table.as_ref().unwrap_or(alias).clone()),
                ..Mapping::default()
            };
            let allowed = |m: &Mapping| {
                self.access
                    .as_ref()
                    .is_none_or(|a| a.check(self, m).is_ok())
            };
            if !allowed(&mapping) {
                continue;
            }
            let mut fields = BTreeMap::new();
            for (name, ty) in &entity.columns {
                mapping.field = Some(name.clone());
                if !self.scope.contains_key(name) && allowed(&mapping) {
                    let kind = match ty {
                        sql::Type::Text => "STRING",
                        sql::Type::Integer => "INTEGER",
                        sql::Type::Number => "NUMBER",
                        sql::Type::Boolean => "BOOLEAN",
                    };
                    fields.insert(name.clone(), kind.to_owned());
                }
            }
            datasets.insert(alias.clone(), fields);
        }
        datasets
    }

    // The host and the executor lower the same immutable policy declarations.
    // No connection, environment access or schema probe is needed for authorization.
    fn mapping(&self, kind: &str, id: &str, d: &V, plan: Option<&FeatureQuery>) -> Result<Mapping> {
        let lookup = &d["lookup"];
        if self.driver == "redis" {
            if kind != "lookup" || !lookup["key"].is_string() {
                return Err(invalid());
            }
            return Ok(Mapping {
                current: true,
                json: self.json,
                ..Mapping::default()
            });
        }
        let logical = match kind {
            "lookup" if lookup["by"].is_object() => d["from"].as_str().ok_or_else(invalid)?,
            "feature" => d["from"].as_str().ok_or_else(invalid)?,
            "list" => d["from"].as_str().unwrap_or(id),
            _ => return Err(invalid()),
        };
        let defaults = Entity::default();
        let entity = self.entities.get(logical).unwrap_or(&defaults);
        let mut m = Mapping {
            table: Some(entity.table.as_deref().unwrap_or(logical).to_owned()),
            current: entity.visible_at.is_none() && !entity.append_only,
            visible_at: entity.visible_at.clone(),
            watermark: entity.watermark.clone(),
            source_revision: entity.source_revision.clone(),
            expires_at: entity.expires_at.clone(),
            found: entity.found.clone(),
            cache_ttl_seconds: entity.cache_ttl_seconds,
            json: entity.json,
            ..Mapping::default()
        };
        match kind {
            "lookup" => {
                if entity.field.is_some() {
                    return Err(invalid());
                }
                let field = lookup["field"].as_str().unwrap_or(id);
                m.field = Some(field.into());
                m.keys = lookup["by"]
                    .as_object()
                    .ok_or_else(invalid)?
                    .keys()
                    .cloned()
                    .collect();
                m.keys.sort();
            }
            "list" => {
                m.field = Some(entity.field.as_deref().unwrap_or("members").into());
            }
            "feature" => {
                let dimension = d["dimension"].as_str().ok_or_else(invalid)?;
                m.keys.push(dimension.into());
                if d["type"] == "AGGREGATION" && entity.field.is_none() {
                    let q = plan
                        .ok_or_else(|| err("E_BINDING", "aggregation requires a compiled query"))?;
                    if q.entity != logical || q.dimension != dimension {
                        return Err(invalid());
                    }
                    m.events = Some(Events::from_query(q, d, entity)?);
                } else {
                    // TEMPORAL and pre-grouped event histories use a row-array snapshot.
                    m.field = Some(entity.field.as_deref().unwrap_or("records").into());
                    m.json = true;
                }
            }
            _ => return Err(invalid()),
        }
        if m.events.is_none() {
            if entity.append_only || entity.available_at.is_some() {
                return Err(invalid());
            }
            for key in &m.keys {
                if let Some(ty) = entity.columns.get(key) {
                    m.key_types.insert(key.clone(), *ty);
                }
            }
        }
        if (m.expires_at.is_some() && kind != "list") || (m.found.is_some() && kind != "lookup") {
            return Err(invalid());
        }
        self.validate_mapping(id, &m)?;
        if let Some(access) = &self.access {
            access.check(self, &m)?;
        }
        Ok(m)
    }

    fn validate_mapping(&self, id: &str, m: &Mapping) -> Result<()> {
        if id.trim().is_empty()
            || (m.current || m.events.as_ref().is_some_and(|e| e.append_only))
                == m.visible_at.is_some()
            || m.watermark.is_some() != m.source_revision.is_some()
            || m.current && m.watermark.is_some()
        {
            return Err(invalid());
        }
        if let Some(expiry) = &m.expires_at {
            identifier(expiry)?;
            if !m.keys.is_empty()
                || m.found.is_some()
                || m.watermark.is_some()
                || m.events.is_some()
                || m.json
            {
                return Err(invalid());
            }
        }
        if let Some(events) = &m.events {
            if m.current == events.append_only
                || events.append_only && (events.available_at.is_none() || m.watermark.is_some())
                || m.json
                || m.field.is_some()
                || m.found.is_some()
                || m.keys.len() != 1
                || m.cache_ttl_seconds != 0
            {
                return Err(invalid());
            }
            identifier(&events.timestamp)?;
            if let Some(col) = &events.available_at {
                identifier(col)?;
            }
            for field in events.columns.keys() {
                identifier(field)?;
            }
        }
        let table = m.table.as_deref().ok_or_else(invalid)?;
        let names: Vec<_> = table.split('.').collect();
        if names.len() > 2
            || names.len() == 1 && self.default_schema.is_none() && self.driver != "mysql"
        {
            return Err(invalid());
        }
        for name in names {
            identifier(name)?;
        }
        for name in m
            .keys
            .iter()
            .chain(m.field.iter())
            .chain(m.visible_at.iter())
            .chain(m.watermark.iter())
            .chain(m.source_revision.iter())
            .chain(m.found.iter())
        {
            identifier(name)?;
        }
        if m.keys.windows(2).any(|w| w[0] >= w[1])
            || m.keys.iter().any(|k| self.scope.contains_key(k))
        {
            return Err(invalid());
        }
        Ok(())
    }

    /// Physical identifiers used by a compiled declaration, excluding fixed scope.
    pub fn sql_access(
        &self,
        kind: &str,
        id: &str,
        d: &V,
        plan: Option<&FeatureQuery>,
    ) -> Result<(String, std::collections::BTreeSet<String>)> {
        let m = self.mapping(kind, id, d, plan)?;
        let columns = m.columns();
        Ok((m.table.ok_or_else(invalid)?, columns))
    }
}

/// Created by the host for a single diagnostic request. No process-wide log.
#[derive(Default)]
pub struct QueryTrace(Mutex<Vec<V>>);

impl QueryTrace {
    pub fn entries(&self) -> Vec<V> {
        self.0
            .lock()
            .map(|entries| entries.clone())
            .unwrap_or_default()
    }
}

// Multiple revisions can share a runtime during reload. Entries live as long
// as their compiled policy and are selected by the complete declaration.
struct Prepared {
    plan: Option<Weak<FeatureQuery>>,
    kind: String,
    mapping: Mapping,
    strict: bool,
    declaration: V,
    template: Option<Template>,
}

enum Database {
    Unconfigured,
    Pg(sqlx::PgPool),
    Sqlite(sqlx::SqlitePool),
    MySql(sqlx::MySqlPool),
    Redis(redis::Client),
    ClickHouse(reqwest::Client, reqwest::Url),
}
pub struct Source {
    config: Config,
    lists: Mutex<BTreeMap<String, ListSnapshot>>,
    db: Database,
    prepared_only: bool,
    queries: RwLock<BTreeMap<String, Vec<Arc<Prepared>>>>,
    // Per binding and per Runtime. Only authoritative positive Lookup observations are reusable.
    hits: std::sync::atomic::AtomicU64,
    misses: std::sync::atomic::AtomicU64,
    cache: Mutex<BTreeMap<String, (Instant, V)>>,
}
struct ListSnapshot {
    cutoff: Option<i64>,
    mode: String,
    loaded: Instant,
    entries: std::sync::Arc<codel_engine::StaticList>,
}
type Rows = Vec<Vec<V>>;

impl Source {
    pub fn cache_stats(&self) -> V {
        use std::sync::atomic::Ordering::Relaxed;
        let hits = self.hits.load(Relaxed);
        let misses = self.misses.load(Relaxed);
        json!({"hits":hits,"misses":misses,"hit_rate":hits as f64/(hits+misses).max(1) as f64})
    }
    pub fn clear_cache(&self) -> Result<()> {
        self.cache.lock().map_err(|_| invalid())?.clear();
        self.lists.lock().map_err(|_| invalid())?.clear();
        Ok(())
    }
    /// Excludes the database URL and connection credentials.
    pub fn binding_manifest(&self, call: &Call) -> V {
        let cfg = &self.config;
        let logical = &call.declaration["from"];
        json!([
            cfg.driver,
            config_env_key(&cfg.url)
                .ok()
                .flatten()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    use sha2::{Digest, Sha256};
                    format!("sha256:{:x}", Sha256::digest(cfg.url.as_bytes()))
                }),
            cfg.default_schema,
            cfg.key_prefix,
            cfg.scope,
            logical.as_str().and_then(|name| cfg.entities.get(name)),
            cfg.json
        ])
    }
    fn connect(config: &Config) -> Result<Database> {
        if config.optional && !matches!(config.driver.as_str(), "postgres" | "mysql" | "risingwave")
        {
            return Err(invalid());
        }
        let url = match resolve_optional(&config.url)? {
            Some(url) => url,
            None if config.optional => return Ok(Database::Unconfigured),
            None => return Err(err("E_BINDING", "required provider URL is unset")),
        };
        let size = config.pool_size;
        Ok(match config.driver.as_str() {
            "risingwave" | "postgres" => Database::Pg(
                sqlx::postgres::PgPoolOptions::new()
                    .max_connections(size)
                    .connect_lazy(&url)
                    .map_err(|_| invalid())?,
            ),
            "mysql" => {
                let options = url
                    .parse::<sqlx::mysql::MySqlConnectOptions>()
                    .map_err(|_| invalid())?;
                if config.default_schema.is_none()
                    && options.get_database().is_none_or(str::is_empty)
                {
                    return Err(invalid());
                }
                Database::MySql(
                    sqlx::mysql::MySqlPoolOptions::new()
                        .max_connections(size)
                        .connect_lazy_with(options),
                )
            }
            "sqlite" => Database::Sqlite(
                sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(size)
                    .connect_lazy_with(
                        url.parse::<sqlx::sqlite::SqliteConnectOptions>()
                            .map_err(|_| invalid())?
                            .read_only(true),
                    ),
            ),
            "redis" => Database::Redis(redis::Client::open(url).map_err(|_| invalid())?),
            "clickhouse" => {
                let url = reqwest::Url::parse(&url).map_err(|_| invalid())?;
                if !matches!(url.scheme(), "https" | "http")
                    || url.query().is_some()
                    || url.fragment().is_some()
                {
                    return Err(invalid());
                }
                Database::ClickHouse(super::http::client()?, url)
            }
            _ => return Err(invalid()),
        })
    }

    pub fn open(config: Config) -> Result<Self> {
        let size = config.pool_size;
        if !(1..=256).contains(&size)
            || !(1..=120000).contains(&config.timeout_ms)
            || (config.driver == "redis"
                && (!config.entities.is_empty() || !config.scope.is_empty()))
            || (config.driver != "redis" && config.json)
        {
            return Err(invalid());
        }
        let db = Self::connect(&config)?;
        if matches!(db, Database::Redis(_)) {
            let prefix = config
                .key_prefix
                .as_deref()
                .and_then(|p| p.strip_suffix(':'))
                .ok_or_else(invalid)?;
            if prefix == "codel"
                || prefix.is_empty()
                || prefix.len() > 256
                || !prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            {
                return Err(invalid());
            }
        } else if config.key_prefix.is_some() {
            return Err(invalid());
        }
        if let Some(schema) = &config.default_schema {
            identifier(schema)?;
        }
        for (k, v) in &config.scope {
            identifier(k)?;
            if !matches!(v, V::String(_) | V::Bool(_) | V::Number(_)) {
                return Err(invalid());
            }
        }
        Ok(Self {
            queries: RwLock::default(),
            prepared_only: false,
            db,
            config,
            hits: Default::default(),
            misses: Default::default(),
            cache: Mutex::default(),
            lists: Mutex::default(),
        })
    }
    /// A repository can only execute declarations prepared by its checked policy.
    pub fn require_prepared(&mut self) {
        self.prepared_only = true;
    }

    fn compile(
        &self,
        kind: &str,
        id: &str,
        d: &V,
        strict: bool,
        plan: Option<&Arc<FeatureQuery>>,
    ) -> Result<Prepared> {
        let m = self.config.mapping(kind, id, d, plan.map(AsRef::as_ref))?;
        if strict && (m.watermark.is_none() || m.cache_ttl_seconds > 0) {
            return Err(invalid());
        }
        let template = if self.config.driver == "redis" {
            None
        } else if m.events.is_some() {
            Some(Template::events(
                &self.config,
                &m,
                plan.ok_or_else(invalid)?,
                d,
            )?)
        } else {
            Some(Template::snapshot(&self.config, id, &m, strict)?)
        };
        Ok(Prepared {
            plan: plan.map(Arc::downgrade),
            declaration: d.clone(),
            kind: kind.into(),
            mapping: m,
            strict,
            template,
        })
    }

    pub fn prepare(
        &self,
        kind: &str,
        id: &str,
        d: &V,
        strict: bool,
        plan: Option<&Arc<FeatureQuery>>,
    ) -> Result<()> {
        let item = Arc::new(self.compile(kind, id, d, strict, plan)?);
        let mut queries = self.queries.write().map_err(|_| invalid())?;
        let entries = queries.entry(id.to_owned()).or_default();
        entries.retain(|p| match &p.plan {
            Some(owner) => {
                owner.strong_count() > 0
                    && !item
                        .plan
                        .as_ref()
                        .is_some_and(|current| current.ptr_eq(owner))
            }
            None => p.kind != kind,
        });
        entries.push(item);
        Ok(())
    }

    fn prepared(&self, c: &Call, strict: bool) -> Result<Arc<Prepared>> {
        let prepared = self
            .queries
            .read()
            .map_err(|_| invalid())?
            .get(&c.id)
            .and_then(|entries| {
                entries.iter().find(|p| {
                    p.kind == c.kind && p.strict == strict && p.declaration == c.declaration
                })
            })
            .cloned();
        if let Some(p) = prepared {
            return Ok(p);
        }
        if self.prepared_only {
            return Err(err("E_BINDING", "query was not prepared for this policy"));
        }
        // Direct standalone Provider calls have no Program. Event SQL always
        // requires a compiler-produced FeatureQuery and cannot use this path.
        self.compile(&c.kind, &c.id, &c.declaration, strict, None)
            .map(Arc::new)
    }

    pub async fn read(
        &self,
        c: &Call,
        strict: bool,
        started: std::time::SystemTime,
        trace: Option<&QueryTrace>,
    ) -> Result<V> {
        let prepared = self.prepared(c, strict)?;
        let m = &prepared.mapping;
        if m.current {
            let now = started
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| history())?
                .as_secs() as i64;
            if c.as_of != now {
                return Err(history());
            }
        }
        if c.kind == "list" {
            return self.list(c, &prepared, trace).await;
        }
        // Snapshot keys include the cutoff. A later historical request may see
        // a different version, even if the cached response is still recent.
        let cache_key = (m.cache_ttl_seconds > 0 && c.kind == "lookup" && !strict).then(|| {
            json!([
                c.id,
                c.declaration["lookup"],
                c.args,
                (!m.current).then_some(c.as_of)
            ])
            .to_string()
        });
        if let Some(key) = &cache_key {
            let guard = self.cache.lock().map_err(|_| invalid())?;
            if let Some((expiry, value)) = guard.get(key) {
                if *expiry > Instant::now() {
                    self.hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return Ok(value.clone());
                }
            }
        }
        if cache_key.is_some() {
            self.misses
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let result = tokio::time::timeout(
            Duration::from_millis(self.config.timeout_ms),
            self.fetch(c, &prepared, trace),
        )
        .await
        .map_err(|_| err("E_TIMEOUT", "provider timeout"))??;
        if let Some(key) = cache_key {
            if result["found"] == true && key.len() <= 4096 && result.to_string().len() <= 16384 {
                let now = Instant::now();
                if let Some(expiry) = now.checked_add(Duration::from_secs(m.cache_ttl_seconds)) {
                    let mut guard = self.cache.lock().map_err(|_| invalid())?;
                    if guard.len() >= 1024 {
                        guard.retain(|_, (end, _)| *end > now);
                    }
                    if guard.len() < 1024 {
                        guard.insert(key, (expiry, result.clone()));
                    }
                }
            }
        }
        Ok(result)
    }
    async fn list(&self, c: &Call, prepared: &Prepared, trace: Option<&QueryTrace>) -> Result<V> {
        let m = &prepared.mapping;
        let mode = c.declaration["match_type"].as_str().unwrap_or("EXACT");
        let cutoff = (!m.current || m.expires_at.is_some()).then_some(c.as_of);
        let ttl = c.declaration["cache_ttl"]
            .as_u64()
            .unwrap_or(m.cache_ttl_seconds);
        let reload = c.declaration["reload_interval"]
            .as_u64()
            .filter(|n| *n > 0)
            .unwrap_or(u64::MAX);
        let lifetime = Duration::from_secs(ttl.min(reload));
        if !lifetime.is_zero() {
            let cached = self
                .lists
                .lock()
                .map_err(|_| invalid())?
                .get(&c.id)
                .filter(|v| v.mode == mode && v.cutoff == cutoff && v.loaded.elapsed() < lifetime)
                .map(|v| v.entries.clone());
            if let Some(entries) = cached {
                return entries.matches(mode, &c.args).map(V::Bool);
            }
        }
        let rows = tokio::time::timeout(
            Duration::from_millis(self.config.timeout_ms),
            self.fetch(c, prepared, trace),
        )
        .await
        .map_err(|_| err("E_TIMEOUT", "list timeout"))??;
        let V::Array(items) = rows else {
            return Err(invalid());
        };
        let entries = std::sync::Arc::new(codel_engine::StaticList::new(items)?);
        let hit = entries.matches(mode, &c.args)?;
        if !lifetime.is_zero() {
            self.lists.lock().map_err(|_| invalid())?.insert(
                c.id.clone(),
                ListSnapshot {
                    cutoff,
                    mode: mode.to_owned(),
                    loaded: Instant::now(),
                    entries,
                },
            );
        }
        Ok(V::Bool(hit))
    }
    async fn fetch(&self, c: &Call, prepared: &Prepared, trace: Option<&QueryTrace>) -> Result<V> {
        let m = &prepared.mapping;
        let strict = prepared.strict;
        if let Database::Redis(client) = &self.db {
            let key = c.args["key"]
                .as_str()
                .filter(|k| !k.is_empty())
                .ok_or_else(invalid)?;
            let key = format!(
                "{}{key}",
                self.config.key_prefix.as_deref().ok_or_else(invalid)?
            );
            let mut cmd = redis::cmd("GET");
            if c.declaration["lookup"]["field"].is_string() {
                cmd = redis::cmd("HGET");
                cmd.arg(key)
                    .arg(c.args["field"].as_str().ok_or_else(invalid)?);
            } else {
                cmd.arg(key);
            }
            let mut conn = client
                .get_multiplexed_async_connection()
                .await
                .map_err(|_| unavailable())?;
            let value: Option<String> = cmd
                .query_async(&mut conn)
                .await
                .map_err(|_| unavailable())?;
            return match value {
                None => Ok(json!({"found":false})),
                Some(s) => Ok(json!({"found":true,"value":decode(V::String(s),m.json)?})),
            };
        }
        let template = prepared.template.as_ref().ok_or_else(invalid)?;
        let (sql, values) = template.bind(c)?;
        let parameters = trace.map(|_| {
            values
                .iter()
                .map(|v| {
                    if !self.config.trace_parameters {
                        json!("***")
                    } else if v.as_str().is_some_and(|s| s.len() > 512) {
                        json!("…")
                    } else {
                        v.clone()
                    }
                })
                .collect::<Vec<_>>()
        });
        let start = trace.map(|_| Instant::now());
        let result = self.query(sql, values).await;
        let elapsed = start.map(|t| t.elapsed().as_micros());
        let decoded = result.and_then(|mut rows| {
            if let Some(method) = &template.aggregate {
                if m.events.as_ref().is_some_and(|e| e.available_at.is_some())
                    && rows.first_mut().and_then(Vec::pop).and_then(|n| n.as_u64()) != Some(0)
                {
                    return Err(history());
                }
                sql::result(method, rows)
            } else if m.expires_at.is_some() {
                if rows.len() > 10000 || rows.iter().any(|r| r.len() != 1) {
                    return Err(invalid());
                }
                Ok(V::Array(rows.into_iter().flatten().collect()))
            } else {
                self.snapshot(c, m, strict, rows)
            }
        });
        if let (Some(trace), Some(parameters)) = (trace, parameters) {
            if let Ok(mut items) = trace.0.lock() {
                if items.len() < 64 {
                    let mut entry = json!({"resource":c.id,"provider":c.binding,"driver":self.config.driver,
                        "sql":sql,"parameters":parameters,"duration_us":elapsed,
                        "status":if decoded.is_ok() {"ok"}else{"error"}});
                    if template.aggregate.is_some() && self.config.trace_parameters {
                        if let Ok(value) = &decoded {
                            entry["value"] = value["value"].clone();
                        }
                    }
                    items.push(entry);
                }
            }
        }
        decoded
    }
    fn snapshot(&self, c: &Call, m: &Mapping, strict: bool, rows: Rows) -> Result<V> {
        let columns = 1
            + usize::from(m.visible_at.is_some())
            + 2 * usize::from(strict)
            + usize::from(m.found.is_some());
        if rows.len() > 2 || rows.iter().any(|r| r.len() != columns) {
            return Err(invalid());
        }
        let Some(row) = rows.first() else {
            return if m.current && c.kind == "lookup" {
                Ok(json!({"found":false}))
            } else {
                Err(history())
            };
        };
        if !m.current && !row[1].as_i64().is_some_and(|t| t >= 0 && t <= c.as_of) {
            return Err(history());
        }
        if rows.len() > 1 && (m.current || row[1] == rows[1][1]) {
            return Err(if strict {
                stale()
            } else if m.current {
                unavailable()
            } else {
                history()
            });
        }
        let found = if m.found.is_some() {
            match row.last() {
                Some(V::Bool(v)) => *v,
                Some(v) if v == 0 => false,
                Some(v) if v == 1 => true,
                _ => return Err(invalid()),
            }
        } else {
            true
        };
        let data = if !found {
            json!({"found":false})
        } else {
            let v = decode(row[0].clone(), m.json)?;
            if c.kind == "lookup" {
                json!({"found":true,"value":v})
            } else if let Some(rows) = v.as_array() {
                // A snapshot is for exactly one dimension. Never let the engine
                // silently filter malformed or cross-entity records into count zero.
                if c.kind == "feature"
                    && rows.iter().any(|row| {
                        let key = &row[&m.keys[0]];
                        let expected = &c.args["dimension"];
                        if key.is_number() && expected.is_number() {
                            !codel_lang::matches_type(key, "NUMBER")
                                || key.as_f64() != expected.as_f64()
                        } else {
                            key.is_null() || key != expected
                        }
                    })
                {
                    return Err(err("E_BINDING", "invalid dimension in feature snapshot"));
                }
                v
            } else {
                return Err(invalid());
            }
        };
        if strict {
            Ok(
                json!({"data":data,"freshness":{"visible_at":row[1],"watermark":row[2],"source_revision":row[3]}}),
            )
        } else {
            Ok(data)
        }
    }
    async fn query(&self, sql: &str, values: Vec<V>) -> Result<Rows> {
        macro_rules! fetch {
            ($pool:expr,$decode:ident) => {{
                // Rebuild plans after materialized view replacement on RisingWave.
                let mut query = sqlx::query(sql).persistent(false);
                for v in values {
                    query = match v {
                        V::String(s) => query.bind(s),
                        V::Bool(b) => query.bind(b),
                        V::Number(n) if n.is_i64() => query.bind(n.as_i64().unwrap()),
                        V::Number(n) => query.bind(n.as_f64().ok_or_else(invalid)?),
                        _ => return Err(invalid()),
                    }
                }
                query
                    .fetch_all($pool)
                    .await
                    .map_err(|_| unavailable())?
                    .iter()
                    .map(|row| (0..row.len()).map(|i| $decode(row, i)).collect())
                    .collect()
            }};
        }
        match &self.db {
            Database::Unconfigured => Err(unavailable()),
            Database::Pg(pool) => fetch!(pool, pg),
            Database::Sqlite(pool) => fetch!(pool, sqlite),
            Database::MySql(pool) => fetch!(pool, mysql),
            Database::Redis(_) => Err(invalid()),
            Database::ClickHouse(client, base) => {
                let mut url = base.clone();
                url.query_pairs_mut()
                    .append_pair("output_format_json_quote_64bit_integers", "0");
                for (i, v) in values.iter().enumerate() {
                    let s = match v {
                        V::String(s) => s
                            .replace('\\', "\\\\")
                            .replace('\n', "\\n")
                            .replace('\t', "\\t"),
                        _ => v.to_string(),
                    };
                    url.query_pairs_mut()
                        .append_pair(&format!("param_p{}", i + 1), &s);
                }
                let res = client
                    .post(url)
                    .body(format!("{sql} FORMAT JSONCompactEachRow"))
                    .send()
                    .await
                    .map_err(|_| unavailable())?;
                if !res.status().is_success() {
                    return Err(unavailable());
                }
                let data = super::http::body(res).await?;
                serde_json::Deserializer::from_slice(&data)
                    .into_iter::<Vec<V>>()
                    .map(|row| row.map_err(|_| invalid()))
                    .collect()
            }
        }
    }
}
fn decode(value: V, as_json: bool) -> Result<V> {
    if let (true, V::String(s)) = (as_json, &value) {
        return serde_json::from_str(s).map_err(|_| invalid());
    }
    Ok(value)
}
macro_rules! get {
    ($r:ident,$i:ident,$t:ty) => {
        $r.try_get::<$t, _>($i).map_err(|_| invalid())?
    };
}
fn number(n: f64) -> Result<V> {
    serde_json::Number::from_f64(n)
        .map(V::Number)
        .ok_or_else(invalid)
}
fn decimal(n: sqlx::types::BigDecimal) -> Result<V> {
    use num_traits::ToPrimitive;
    if n.is_integer() {
        codel_lang::integer(n.to_i128().ok_or_else(invalid)?)
    } else {
        number(n.to_f64().ok_or_else(invalid)?)
    }
}
fn pg(row: &sqlx::postgres::PgRow, i: usize) -> Result<V> {
    use sqlx::types::{
        chrono::{DateTime, NaiveDate, NaiveDateTime, Utc},
        BigDecimal,
    };
    if row.try_get_raw(i).map_err(|_| invalid())?.is_null() {
        return Ok(V::Null);
    }
    Ok(match row.column(i).type_info().name() {
        "BOOL" => json!(get!(row, i, bool)),
        "INT2" => json!(get!(row, i, i16)),
        "INT4" => json!(get!(row, i, i32)),
        "INT8" => codel_lang::integer(get!(row, i, i64) as i128)?,
        "FLOAT4" => number(get!(row, i, f32) as f64)?,
        "FLOAT8" => number(get!(row, i, f64))?,
        "NUMERIC" => decimal(get!(row, i, BigDecimal))?,
        "VARCHAR" | "TEXT" | "BPCHAR" => V::String(get!(row, i, String)),
        "JSON" | "JSONB" => get!(row, i, V),
        "TIMESTAMPTZ" => json!(get!(row, i, DateTime<Utc>).to_rfc3339()),
        "TIMESTAMP" => json!(get!(row, i, NaiveDateTime).to_string()),
        "DATE" => json!(get!(row, i, NaiveDate).to_string()),
        _ => return Err(invalid()),
    })
}
fn sqlite(row: &sqlx::sqlite::SqliteRow, i: usize) -> Result<V> {
    let raw = row.try_get_raw(i).map_err(|_| invalid())?;
    if raw.is_null() {
        return Ok(V::Null);
    }
    Ok(match raw.type_info().name() {
        "INTEGER" | "INT4" => codel_lang::integer(get!(row, i, i64) as i128)?,
        "REAL" => number(get!(row, i, f64))?,
        "BOOLEAN" => json!(get!(row, i, bool)),
        "TEXT" => V::String(get!(row, i, String)),
        _ => return Err(invalid()),
    })
}
fn mysql(row: &sqlx::mysql::MySqlRow, i: usize) -> Result<V> {
    if row.try_get_raw(i).map_err(|_| invalid())?.is_null() {
        return Ok(V::Null);
    }
    Ok(match row.column(i).type_info().name() {
        "BOOLEAN" => json!(get!(row, i, bool)),
        "TINYINT" | "SMALLINT" | "INT" | "MEDIUMINT" | "BIGINT" => {
            codel_lang::integer(get!(row, i, i64) as i128)?
        }
        "TINYINT UNSIGNED" | "SMALLINT UNSIGNED" | "INT UNSIGNED" | "MEDIUMINT UNSIGNED"
        | "BIGINT UNSIGNED" => codel_lang::integer(get!(row, i, u64) as i128)?,
        "DECIMAL" => decimal(get!(row, i, sqlx::types::BigDecimal))?,
        "DATETIME" | "TIMESTAMP" => {
            json!(get!(row, i, sqlx::types::chrono::NaiveDateTime).to_string())
        }
        "DATE" => json!(get!(row, i, sqlx::types::chrono::NaiveDate).to_string()),
        "FLOAT" => number(get!(row, i, f32) as f64)?,
        "DOUBLE" => number(get!(row, i, f64))?,
        "VARCHAR" | "TEXT" | "CHAR" | "LONGTEXT" | "MEDIUMTEXT" | "TINYTEXT" => {
            V::String(get!(row, i, String))
        }
        "JSON" => get!(row, i, V),
        _ => return Err(invalid()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn missing_url(driver: &str, optional: bool) -> Config {
        serde_json::from_value(json!({
            "driver":driver,"optional":optional,"url":"${CODEL_TEST_MISSING_SQL_URL_97B13}",
            "default_schema":"demo"
        }))
        .unwrap()
    }

    #[test]
    fn optional_sql_still_validates_and_fails_on_use() {
        for driver in ["mysql", "postgres", "risingwave"] {
            assert!(Source::open(missing_url(driver, false)).is_err());
            let source = Source::open(missing_url(driver, true)).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            assert!(runtime.block_on(source.query("SELECT 1", vec![])).is_err());
            let mut bad = missing_url(driver, true);
            bad.default_schema = Some("bad schema".into());
            assert!(Source::open(bad).is_err());
        }
        assert!(Source::open(missing_url("sqlite", true)).is_err());
    }

    #[test]
    fn only_mysql_can_use_the_url_database_for_unqualified_tables() {
        for driver in ["mysql", "postgres", "risingwave"] {
            let mut config = missing_url(driver, true);
            config.default_schema = None;
            let d = json!({"from":"reports","lookup":{"by":{"id":1}}});
            assert_eq!(
                config.sql_access("lookup", "score", &d, None).is_ok(),
                driver == "mysql"
            );
        }
    }
}
