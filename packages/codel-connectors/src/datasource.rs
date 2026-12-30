mod access;
pub use access::SqlAccess;
mod dialect;
mod scans;
mod schema;
pub use scans::EvaluationScans;
mod sql;
use super::*;
use codel_engine::Call;
use codel_lang::json;
use codel_lang::FeatureQuery;
use serde::Deserialize;
use sql::{Events, Template};
#[cfg(feature = "sql-network")]
use sqlx::Column;
use sqlx::{Row, TypeInfo, ValueRef};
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
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(skip)]
    pub access: Option<SqlAccess>,
    #[serde(skip)]
    queries: BTreeMap<String, DatasetPlan>,
    pub driver: String,
    pub url: String,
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
}

#[derive(Clone, Default, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
struct Entity {
    table: Option<String>,
    #[serde(rename = "fields")]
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

#[derive(Clone, Default)]
struct DatasetPlan {
    timestamp: Option<String>,
    redis: Option<RedisPlan>,
    lookup_keys: Vec<String>,
    aggregate: Vec<String>,
    temporal: Vec<String>,
}

#[derive(Default)]
struct Mapping {
    #[cfg_attr(not(feature = "redis"), allow(dead_code))]
    redis: Option<RedisRead>,
    // A snapshot can be keyed by a later equality in where.all.
    key_predicate: Option<usize>,
    table: Option<String>,
    events: Option<Events>,
    field: Option<String>,
    field_type: Option<sql::Type>,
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

#[derive(Clone, serde::Serialize)]
pub enum RedisPlan {
    Value(String),
    Hash(BTreeMap<String, String>),
    Json(BTreeMap<String, String>),
}

#[cfg_attr(not(feature = "redis"), allow(dead_code))]
enum RedisRead {
    Value(String),
    Hash(String, String),
    Json(String, String),
}

impl RedisPlan {
    fn select(&self, id: &str, lookup: &V) -> Result<RedisRead> {
        let name = codel_lang::lookup_field(id, lookup);
        let select =
            |fields: &BTreeMap<String, String>| fields.get(name).cloned().ok_or_else(invalid);
        Ok(match self {
            Self::Value(ty) if lookup.get("field").is_none() => RedisRead::Value(ty.clone()),
            Self::Value(_) => return Err(invalid()),
            Self::Hash(fields) => RedisRead::Hash(name.into(), select(fields)?),
            Self::Json(fields) => RedisRead::Json(name.into(), select(fields)?),
        })
    }
}

impl RedisRead {
    #[cfg(feature = "redis")]
    fn command(&self, key: &str) -> redis::Cmd {
        let mut cmd = redis::Cmd::new();
        match self {
            Self::Hash(field, _) => cmd.arg("HGET").arg(key).arg(field),
            _ => cmd.arg("GET").arg(key),
        };
        cmd
    }

    #[cfg(any(feature = "redis", test))]
    fn result(&self, raw: Option<String>) -> Result<V> {
        let missing = || json!({"found":false});
        let Some(raw) = raw else {
            return Ok(missing());
        };
        let (value, ty) = match self {
            Self::Json(field, ty) => {
                let mut doc: V = serde_json::from_str(&raw).map_err(|_| invalid())?;
                let Some(value) = doc.as_object_mut().ok_or_else(invalid)?.remove(field) else {
                    return Ok(missing());
                };
                (value, ty)
            }
            Self::Value(ty) | Self::Hash(_, ty) => {
                let value = if ty == "STRING" {
                    V::String(raw)
                } else {
                    serde_json::from_str(&raw).map_err(|_| invalid())?
                };
                (value, ty)
            }
        };
        if !value.is_null() && !codel_lang::matches_type(&value, ty) {
            return Err(err("E_BINDING", format!("Redis lookup expected {ty}")));
        }
        Ok(json!({"found":true,"value":value}))
    }
}

impl Mapping {
    #[cfg(any(feature = "redis", test))]
    fn redis_key(&self, prefix: &str, values: &V) -> Result<String> {
        let values = values.as_object().ok_or_else(invalid)?;
        if self.keys.is_empty() || values.len() != self.keys.len() {
            return Err(invalid());
        }
        let mut out = prefix.to_owned();
        for (i, name) in self.keys.iter().enumerate() {
            let part = values
                .get(name)
                .and_then(V::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    err(
                        "E_BINDING",
                        format!("Redis key {name} requires a nonempty string"),
                    )
                })?;
            // ("a:b", "c") and ("a", "b:c") must not address the same record.
            if self.keys.len() > 1 && part.contains(':') {
                return Err(err(
                    "E_BINDING",
                    format!("Redis key component {name} cannot contain ':'"),
                ));
            }
            if i != 0 {
                out.push(':');
            }
            out.push_str(part);
        }
        Ok(out)
    }
}

impl Config {
    pub fn set_feature_contract(
        &mut self,
        id: &str,
        contract: &V,
        redis: Option<RedisPlan>,
    ) -> Result<()> {
        let timestamp = contract["timestamp"].as_str();
        if let Some(entity) = self.entities.get(id) {
            if (entity.append_only || entity.available_at.is_some())
                && (contract.get("aggregate").is_none()
                    || entity.field.is_some()
                    || contract.get("lookup").is_some()
                    || contract.get("temporal").is_some())
            {
                return Err(err(
                    "E_BINDING",
                    format!("{id}: SQL event visibility requires an aggregate-only event source"),
                ));
            }
        }
        if contract.get("aggregate").is_some() {
            let entity = self.entities.get(id).ok_or_else(invalid)?;
            // Reject impossible raw event mappings before exporting a catalog.
            // A publication column may still be supplied by the Feature.
            if entity.field.is_none()
                && (entity.visible_at.is_some()
                    || entity.watermark.is_some()
                    || entity.source_revision.is_some()
                    || entity.expires_at.is_some()
                    || entity.found.is_some()
                    || entity.json
                    || entity.cache_ttl_seconds != 0)
            {
                return Err(err(
                    "E_BINDING",
                    format!("{id}: incompatible SQL event mapping"),
                ));
            }
            if let (None, Some(field)) = (&entity.field, &entity.available_at) {
                sql::check_publication_type(entity, field)?;
            }
            if entity.field.is_none()
                && timestamp.and_then(|name| entity.columns.get(name)) != Some(&sql::Type::Integer)
            {
                return Err(err(
                    "E_BINDING",
                    format!("{id}: SQL event timestamp must be INTEGER seconds"),
                ));
            }
        }
        let names = |values: &V| {
            codel_lang::items(values)
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        };
        self.queries.insert(
            id.to_owned(),
            DatasetPlan {
                timestamp: timestamp.map(str::to_owned),
                redis,
                lookup_keys: names(&contract["lookup"]["keys"]),
                aggregate: names(&contract["aggregate"]["dimensions"]),
                temporal: names(&contract["temporal"]["dimensions"]),
            },
        );
        Ok(())
    }

    /// Only logical aliases and declared input types. Apply the same physical
    /// table/column grants used by the query planner, without connecting.
    pub fn catalog_datasets(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        self.dataset_types(true)
    }
    /// Check contract references before projecting the host's grants.
    pub fn declared_dataset_types(&self) -> BTreeMap<String, BTreeMap<String, String>> {
        self.dataset_types(false)
    }
    fn dataset_types(&self, authorized: bool) -> BTreeMap<String, BTreeMap<String, String>> {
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
            if authorized && !allowed(&mapping) {
                continue;
            }
            let mut fields = BTreeMap::new();
            for (name, ty) in &entity.columns {
                mapping.field = Some(name.clone());
                if !authorized || (!self.scope.contains_key(name) && allowed(&mapping)) {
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
            let dataset = self
                .queries
                .get(codel_lang::text(&d["from"]))
                .ok_or_else(invalid)?;
            let equals = lookup["equals"].as_object().ok_or_else(invalid)?;
            if kind != "lookup"
                || equals.is_empty()
                || dataset.lookup_keys.len() != equals.len()
                || !dataset
                    .lookup_keys
                    .iter()
                    .all(|name| equals.contains_key(name))
            {
                return Err(invalid());
            }
            return Ok(Mapping {
                // The binding, never predicate order or map iteration, defines the physical key.
                keys: dataset.lookup_keys.clone(),
                redis: Some(
                    dataset
                        .redis
                        .as_ref()
                        .ok_or_else(invalid)?
                        .select(id, lookup)?,
                ),
                current: true,
                ..Mapping::default()
            });
        }
        let logical = match kind {
            "lookup" if lookup["equals"].is_object() => d["from"].as_str().ok_or_else(invalid)?,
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
                let field = codel_lang::lookup_field(id, lookup);
                m.field = Some(field.into());
                m.field_type = entity.columns.get(field).copied();
                m.keys = lookup["equals"]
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
                if let (Some(dataset), Some(query)) = (self.queries.get(logical), plan) {
                    let dims = if d["type"] == "TEMPORAL" {
                        &dataset.temporal
                    } else {
                        &dataset.aggregate
                    };
                    if !dims.iter().any(|k| k == dimension) {
                        let index = query
                            .access_predicate(|col| dims.iter().any(|k| k == col))
                            .ok_or_else(invalid)?;
                        m.keys[0] = query.predicates[index].path[0].clone();
                        m.key_predicate = Some(index);
                    }
                }
                if d["type"] == "AGGREGATION" && entity.field.is_none() {
                    let q = plan
                        .ok_or_else(|| err("E_BINDING", "aggregation requires a compiled query"))?;
                    if q.entity != logical || q.dimension != dimension {
                        return Err(invalid());
                    }
                    let timestamp = self
                        .queries
                        .get(logical)
                        .and_then(|dataset| dataset.timestamp.as_deref())
                        .ok_or_else(|| err("E_BINDING", "missing source timestamp"))?;
                    m.events = Some(Events::from_query(q, d, entity, timestamp)?);
                } else {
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
pub struct QueryTrace {
    entries: Mutex<Vec<V>>,
    physical: std::sync::atomic::AtomicUsize,
    reused: std::sync::atomic::AtomicUsize,
}

impl QueryTrace {
    /// Count logical reads served without a second physical query.
    pub fn reused_scans(&self) -> usize {
        self.reused.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Count SQL attempts, including errors and entries beyond the trace cap.
    pub fn physical_queries(&self) -> usize {
        self.physical.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// At most 64 physical queries. Parameter redaction is independent of reuse.
    pub fn entries(&self) -> Vec<V> {
        self.entries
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
    #[cfg(feature = "pg-wire")]
    Pg(sqlx::PgPool),
    Sqlite(sqlx::SqlitePool),
    #[cfg(feature = "mysql")]
    MySql(sqlx::MySqlPool),
    #[cfg(feature = "redis")]
    Redis(redis::Client),
    #[cfg(feature = "clickhouse")]
    ClickHouse(reqwest::Client, reqwest::Url),
}
pub struct Source {
    identity: Arc<()>,
    config: Config,
    lists: Mutex<BTreeMap<String, ListSnapshot>>,
    db: tokio::sync::OnceCell<Database>,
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
    pub fn check_connector(&self) -> Result<()> {
        require(&self.config.driver)
    }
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
            if cfg.driver == "redis" {
                json!(logical
                    .as_str()
                    .and_then(|name| cfg.queries.get(name))
                    .map(|q| (&q.lookup_keys, &q.redis)))
            } else {
                json!(logical.as_str().and_then(|name| cfg.entities.get(name)))
            }
        ])
    }
    // A successful initialization pins one pool to this provider and runtime.
    // A failed URL resolution leaves the cell empty for a later attempt.
    async fn database(&self) -> Result<&Database> {
        self.db
            .get_or_try_init(|| async { Self::connect(&self.config) })
            .await
    }

    fn connect(config: &Config) -> Result<Database> {
        require(&config.driver)?;
        let url = resolve_config_value(&config.url)?;
        let size = config.pool_size;
        Ok(match config.driver.as_str() {
            #[cfg(feature = "pg-wire")]
            "risingwave" | "postgres" => Database::Pg(
                sqlx::postgres::PgPoolOptions::new()
                    .max_connections(size)
                    .connect_lazy(&url)
                    .map_err(|_| invalid())?,
            ),
            #[cfg(feature = "mysql")]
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
            #[cfg(feature = "redis")]
            "redis" => Database::Redis(redis::Client::open(url).map_err(|_| invalid())?),
            #[cfg(feature = "clickhouse")]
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
        {
            return Err(invalid());
        }
        let variable = config_env_key(&config.url)?;
        let db = if config.driver == "redis" {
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
            // Validate literal URLs now. Other pipelines in the same registry
            // can run without resolving an unused Redis environment variable.
            if variable.is_none()
                && !cfg!(feature = "redis")
                && !config.url.starts_with("redis://")
                && !config.url.starts_with("rediss://")
                && !config.url.starts_with("redis+unix://")
            {
                return Err(invalid());
            }
            if variable.is_some() || !cfg!(feature = "redis") {
                tokio::sync::OnceCell::new()
            } else {
                tokio::sync::OnceCell::new_with(Some(Self::connect(&config)?))
            }
        } else {
            dialect::Dialect::new(&config.driver)?;
            if config.key_prefix.is_some() || config.url.trim().is_empty() {
                return Err(invalid());
            }
            tokio::sync::OnceCell::new()
        };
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
            identity: Arc::new(()),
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
            None => p.kind != kind || p.strict != strict || p.declaration != *d,
        });
        if !self.prepared_only && entries.len() >= 32 {
            if let Some(pos) = entries.iter().position(|p| p.plan.is_none()) {
                entries.remove(pos);
            }
        }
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
        self.read_scoped(c, strict, started, trace, None).await
    }

    pub async fn read_scoped(
        &self,
        c: &Call,
        strict: bool,
        started: std::time::SystemTime,
        trace: Option<&QueryTrace>,
        scans: Option<&EvaluationScans>,
    ) -> Result<V> {
        self.check_connector()?;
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
                c.declaration["from"],
                m.table,
                m.field,
                m.keys,
                m.visible_at,
                m.expires_at,
                m.found,
                m.json,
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
            self.fetch(c, &prepared, trace, scans),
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
        let list_key = json!([
            c.id,
            c.declaration["from"],
            m.table,
            m.field,
            m.keys,
            m.visible_at,
            m.expires_at,
            m.json
        ])
        .to_string();
        if !lifetime.is_zero() {
            let cached = self
                .lists
                .lock()
                .map_err(|_| invalid())?
                .get(&list_key)
                .filter(|v| v.mode == mode && v.cutoff == cutoff && v.loaded.elapsed() < lifetime)
                .map(|v| v.entries.clone());
            if let Some(entries) = cached {
                return entries.matches(mode, &c.args).map(V::Bool);
            }
        }
        let rows = tokio::time::timeout(
            Duration::from_millis(self.config.timeout_ms),
            self.fetch(c, prepared, trace, None),
        )
        .await
        .map_err(|_| err("E_TIMEOUT", "list timeout"))??;
        let V::Array(items) = rows else {
            return Err(invalid());
        };
        let entries = std::sync::Arc::new(codel_engine::StaticList::new(items)?);
        let hit = entries.matches(mode, &c.args)?;
        if !lifetime.is_zero() {
            let mut guard = self.lists.lock().map_err(|_| invalid())?;
            if guard.len() >= 256 && !guard.contains_key(&list_key) {
                if let Some(oldest) = guard
                    .iter()
                    .min_by_key(|(_, v)| v.loaded)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest);
                }
            }
            guard.insert(
                list_key,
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
    async fn fetch(
        &self,
        c: &Call,
        prepared: &Prepared,
        trace: Option<&QueryTrace>,
        scans: Option<&EvaluationScans>,
    ) -> Result<V> {
        let m = &prepared.mapping;
        let strict = prepared.strict;
        #[cfg(feature = "redis")]
        if self.config.driver == "redis" {
            let key = m.redis_key(
                self.config.key_prefix.as_deref().ok_or_else(invalid)?,
                &c.args["key"],
            )?;
            let read = m.redis.as_ref().ok_or_else(invalid)?;
            let cmd = read.command(&key);
            let Database::Redis(client) = self.database().await? else {
                return Err(invalid());
            };
            let mut conn = client
                .get_multiplexed_async_connection()
                .await
                .map_err(|_| unavailable())?;
            let value: Option<String> = cmd
                .query_async(&mut conn)
                .await
                .map_err(|_| unavailable())?;
            return read.result(value);
        }
        let template = prepared.template.as_ref().ok_or_else(invalid)?;
        let (sql, values) = template.bind(c)?;
        // The caller has already checked this logical call's permissions,
        // prepared declaration, admission and clock. Freshness proofs need a fresh read.
        let slot = scans
            .filter(|_| {
                !strict && c.kind == "feature" && (template.reduce.is_some() || m.events.is_none())
            })
            .and_then(|s| s.slot(self, c, sql, &values));
        let reused = slot.as_ref().and_then(|s| s.read(trace));
        let trace = trace.filter(|_| reused.is_none());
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
        let start = trace.map(|t| {
            t.physical
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Instant::now()
        });
        let decoded = if let Some(ty) = template.reduce {
            let method = template.aggregate.as_deref().ok_or_else(invalid)?;
            let input = if ty == sql::Type::Integer {
                "INTEGER"
            } else {
                "NUMBER"
            };
            let reducer = codel_engine::NumericAggregate::new(
                method,
                Some(input),
                c.declaration["percentile"].as_u64().unwrap_or(50),
            )?;
            self.reduce(sql, values, reducer, slot, reused)
                .await
                .map(|value| json!({"aggregate":method,"value":value}))
        } else if let Some(data) = reused {
            let scans::Scan::Snapshot(rows) = data.as_ref() else {
                return Err(invalid());
            };
            self.snapshot(c, m, strict, rows)
        } else {
            self.query(sql, values).await.and_then(|mut rows| {
                if let Some(method) = &template.aggregate {
                    sql::check_flag(
                        rows.first_mut()
                            .and_then(Vec::pop)
                            .and_then(|f| f.as_u64())
                            .ok_or_else(invalid)?,
                    )?;
                    sql::result(method, rows)
                } else if m.expires_at.is_some() {
                    if rows.len() > 10000 || rows.iter().any(|r| r.len() != 1) {
                        return Err(invalid());
                    }
                    Ok(V::Array(rows.into_iter().flatten().collect()))
                } else {
                    let result = self.snapshot(c, m, strict, &rows)?;
                    if let Some(slot) = slot {
                        slot.snapshot(&rows);
                    }
                    Ok(result)
                }
            })
        };
        let elapsed = start.map(|t| t.elapsed().as_micros());
        if let (Some(trace), Some(parameters)) = (trace, parameters) {
            if let Ok(mut items) = trace.entries.lock() {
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
    fn snapshot(&self, c: &Call, m: &Mapping, strict: bool, rows: &Rows) -> Result<V> {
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
            let v = if self.config.driver == "sqlite"
                && c.kind == "lookup"
                && m.field_type == Some(sql::Type::Boolean)
            {
                match v {
                    V::Number(n) if n.as_i64() == Some(0) => V::Bool(false),
                    V::Number(n) if n.as_i64() == Some(1) => V::Bool(true),
                    V::Bool(_) | V::Null => v,
                    _ => {
                        return Err(err(
                            "E_PROVIDER",
                            "SQLite boolean column must contain 0 or 1",
                        ))
                    }
                }
            } else {
                v
            };
            if c.kind == "lookup" {
                json!({"found":true,"value":v})
            } else if let Some(rows) = v.as_array() {
                // A snapshot is for exactly one dimension. Never let the engine
                // silently filter malformed or cross-entity records into count zero.
                if c.kind == "feature"
                    && rows.iter().any(|row| {
                        let key = &row[&m.keys[0]];
                        let expected = m
                            .key_predicate
                            .map_or(&c.args["dimension"], |i| &c.args["filters"][i][2]);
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
        let mut rows = vec![];
        self.query_each(sql, values, |row| {
            rows.push(row);
            Ok(())
        })
        .await?;
        Ok(rows)
    }

    async fn query_each(
        &self,
        sql: &str,
        values: Vec<V>,
        mut receive: impl FnMut(Vec<V>) -> Result<()>,
    ) -> Result<()> {
        use futures_util::TryStreamExt;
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
                let mut stream = query.fetch($pool);
                while let Some(row) = stream.try_next().await.map_err(|_| unavailable())? {
                    receive(
                        (0..row.len())
                            .map(|i| $decode(&row, i))
                            .collect::<Result<_>>()?,
                    )?;
                }
                Ok(())
            }};
        }
        match self.database().await? {
            #[cfg(feature = "pg-wire")]
            Database::Pg(pool) => fetch!(pool, pg),
            Database::Sqlite(pool) => fetch!(pool, sqlite),
            #[cfg(feature = "mysql")]
            Database::MySql(pool) => fetch!(pool, mysql),
            #[cfg(feature = "redis")]
            Database::Redis(_) => Err(invalid()),
            #[cfg(feature = "clickhouse")]
            Database::ClickHouse(client, base) => {
                let mut url = base.clone();
                url.query_pairs_mut()
                    .append_pair("output_format_json_quote_64bit_integers", "0")
                    .append_pair("output_format_json_quote_denormals", "1")
                    .append_pair("output_format_json_quote_decimals", "1");
                for (i, v) in values.iter().enumerate() {
                    let s = match v {
                        V::String(s) => s
                            .replace('\\', "\\\\")
                            .replace('\n', "\\n")
                            .replace('\r', "\\r")
                            .replace('\t', "\\t")
                            .replace('\0', "\\0"),
                        _ => v.to_string(),
                    };
                    url.query_pairs_mut()
                        .append_pair(&format!("param_p{}", i + 1), &s);
                }
                let res = client
                    .post(url)
                    .body(format!("{sql} FORMAT JSONCompactEachRowWithNamesAndTypes"))
                    .send()
                    .await
                    .map_err(|_| unavailable())?;
                if !res.status().is_success() {
                    return Err(unavailable());
                }
                let data = super::http::body(res).await?;
                clickhouse_rows(&data, receive)
            }
        }
    }
}
// Use a single type parser for metadata checks and wire decoding.
fn clickhouse_type(ty: &str) -> Result<&str> {
    let mut t = ty.trim();
    while let Some(inner) = t
        .strip_prefix("NULLABLE(")
        .or_else(|| t.strip_prefix("LOWCARDINALITY("))
    {
        t = inner.strip_suffix(')').ok_or_else(invalid)?.trim();
    }
    if !t.starts_with("DECIMAL") {
        return Ok(t);
    }
    let (base, args) = t
        .strip_suffix(')')
        .and_then(|v| v.split_once('('))
        .ok_or_else(invalid)?;
    let parse = |s: &str| s.trim().parse::<u8>().map_err(|_| invalid());
    let (precision, scale) = match base {
        "DECIMAL" => {
            let (p, s) = args.split_once(',').ok_or_else(invalid)?;
            (parse(p)?, parse(s)?)
        }
        "DECIMAL32" => (9, parse(args)?),
        "DECIMAL64" => (18, parse(args)?),
        "DECIMAL128" => (38, parse(args)?),
        "DECIMAL256" => (76, parse(args)?),
        _ => return Err(invalid()),
    };
    if !(1..=76).contains(&precision) || scale > precision {
        return Err(invalid());
    }
    Ok("DECIMAL")
}

#[cfg(any(feature = "sql-network", feature = "clickhouse", test))]
fn decimal_number(text: &str) -> Result<V> {
    // Parse the complete decimal once, including digits beyond the integer range.
    let n = text.parse::<f64>().map_err(|_| invalid())?;
    if n == 0.0 && text.bytes().any(|b| matches!(b, b'1'..=b'9')) {
        return Err(invalid());
    }
    number(n)
}

// ClickHouse prints whole floats such as 1e16 as JSON integer tokens.
// Decode using column types to preserve NUMBER without widening INTEGER.
// Request quoted nonfinite floats so they cannot become SQL nulls.
#[cfg(any(feature = "clickhouse", test))]
fn clickhouse_rows(data: &[u8], mut receive: impl FnMut(Vec<V>) -> Result<()>) -> Result<()> {
    let mut rows = serde_json::Deserializer::from_slice(data).into_iter::<Vec<V>>();
    let mut header = || rows.next().ok_or_else(invalid)?.map_err(|_| invalid());
    let names = header()?;
    let types = header()?;
    if names.len() != types.len() {
        return Err(invalid());
    }
    let types = types
        .iter()
        .map(|v| {
            let upper = v.as_str().ok_or_else(invalid)?.to_ascii_uppercase();
            clickhouse_type(&upper).map(str::to_owned)
        })
        .collect::<Result<Vec<_>>>()?;
    for row in rows {
        let mut row = row.map_err(|_| invalid())?;
        if row.len() != types.len() {
            return Err(invalid());
        }
        for (v, ty) in row.iter_mut().zip(&types) {
            if v.is_null() {
                continue;
            }
            *v = match ty.as_str() {
                "DECIMAL" => match v.as_str() {
                    Some(s) => decimal_number(s)?,
                    None => number(v.as_f64().ok_or_else(invalid)?)?,
                },
                "FLOAT64" => number(v.as_f64().ok_or_else(invalid)?)?,
                "FLOAT32" => number(v.as_f64().ok_or_else(invalid)? as f32 as f64)?,
                "INT8" | "INT16" | "INT32" | "INT64" => {
                    codel_lang::integer(v.as_i64().ok_or_else(invalid)? as i128)?
                }
                "UINT8" | "UINT16" | "UINT32" | "UINT64" => {
                    codel_lang::integer(v.as_u64().ok_or_else(invalid)? as i128)?
                }
                _ => continue,
            };
        }
        receive(row)?;
    }
    Ok(())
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
#[cfg(feature = "sql-network")]
fn decimal(n: sqlx::types::BigDecimal) -> Result<V> {
    use num_traits::ToPrimitive;
    // Preserve exact, safe integer lookups. Larger whole decimals are NUMBER.
    if n.is_integer() {
        if let Some(i) = n
            .to_i64()
            .filter(|i| i.unsigned_abs() <= codel_lang::MAX_INT as u64)
        {
            return Ok(json!(i));
        }
    }
    decimal_number(&n.to_string())
}
#[cfg(feature = "pg-wire")]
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
#[cfg(feature = "mysql")]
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

    #[test]
    fn clickhouse_decodes_integer_tokens_by_column_type() {
        let mut rows = Vec::new();
        clickhouse_rows(
            br#"["x","y","z"]
            ["Nullable(Float64)","Float32","Int64"]
            [10000000000000000, 4, 4]
            [null, 0.1, -7]"#,
            |v| {
                rows.push(v);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            json!(rows),
            json!([[1e16, 4.0, 4], [null, 0.1_f32 as f64, -7]])
        );
        for (ty, cell) in [
            ("Int64", "9007199254740992"),
            ("UInt64", "18446744073709551615"),
            ("Int64", "1.5"),
            ("Float64", r#""nan""#),
        ] {
            let data = format!(r#"["x"] ["{ty}"] [{cell}]"#);
            assert!(clickhouse_rows(data.as_bytes(), |_| panic!("unexpected row")).is_err());
        }
        for data in ["", r#"["x"]"#, r#"["x"] []"#, r#"["x"] ["Int64"] [1,2]"#] {
            assert!(clickhouse_rows(data.as_bytes(), |_| panic!("unexpected row")).is_err());
        }
    }

    #[test]
    fn decimals_preserve_number_type_and_round_once() {
        let mut rows = Vec::new();
        clickhouse_rows(
            br#"["a","b","c","d"]
        ["LowCardinality(Nullable(Decimal(18, 1)))","Decimal32(3)","Decimal128(2)","Decimal256(5)"]
        [10000000000000000,4,"12.34",null]
        ["10000000000000000.0","4.000",12.34,"0.12500"]"#,
            |row| {
                rows.push(row);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            json!(rows),
            json!([[1e16, 4.0, 12.34, null], [1e16, 4.0, 12.34, 0.125]])
        );
        for (ty, cell) in [
            ("Decimal(2,3)", "4"),
            ("Decimal(77,0)", "0"),
            ("Decimal64(2)", r#""nan""#),
            ("Decimal32(3)", r#""1e400""#),
        ] {
            let data = format!(r#"["x"] ["{ty}"] [{cell}]"#);
            assert_eq!(
                clickhouse_rows(data.as_bytes(), |_| panic!())
                    .unwrap_err()
                    .code,
                "E_BINDING"
            );
        }
    }

    fn missing_url(driver: &str) -> Config {
        serde_json::from_value(json!({
            "driver":driver,"url":"${CODEL_TEST_MISSING_SQL_URL_97B13}",
            "default_schema":"demo"
        }))
        .unwrap()
    }

    #[test]
    fn redis_reads_decode_the_declared_scalar_and_only_the_selected_member() {
        let found = |v: V| json!({"found":true, "value":v});
        let missing = json!({"found":false});
        for (kind, raw, expected) in [
            ("STRING", "00123", json!("00123")),
            ("STRING", "true", json!("true")),
            ("INTEGER", "42", json!(42)),
            ("NUMBER", "42.5", json!(42.5)),
            ("BOOLEAN", "false", json!(false)),
        ] {
            let value = RedisRead::Value(kind.into());
            let hash = RedisRead::Hash("amount".into(), kind.into());
            for read in [value, hash] {
                assert_eq!(
                    read.result(Some(raw.into())).unwrap(),
                    found(expected.clone())
                );
                assert_eq!(read.result(None).unwrap(), missing);
            }
            let read = RedisRead::Json("amount".into(), kind.into());
            let doc = json!({"amount":expected,"ignored":{"other":1}});
            assert_eq!(read.result(Some(doc.to_string())).unwrap(), found(expected));
        }
        let read = RedisRead::Json("amount".into(), "INTEGER".into());
        assert_eq!(read.result(None).unwrap(), missing);
        assert_eq!(read.result(Some(r#"{"other":1}"#.into())).unwrap(), missing);
        assert_eq!(
            read.result(Some(r#"{"amount":null}"#.into())).unwrap(),
            found(V::Null)
        );
        for bad in [
            "{",
            "null",
            "[]",
            "123",
            r#"{"amount":"42"}"#,
            r#"{"amount":{}}"#,
            r#"{"amount":false}"#,
        ] {
            assert_eq!(read.result(Some(bad.into())).unwrap_err().code, "E_BINDING");
        }
        let scalar = RedisRead::Value("INTEGER".into());
        for bad in ["", "oops", "true", "1.5", "9007199254740992"] {
            assert_eq!(
                scalar.result(Some(bad.into())).unwrap_err().code,
                "E_BINDING"
            );
        }
    }

    #[test]
    fn redis_keys_follow_declared_order_and_keep_single_keys_intact() {
        let mut m = Mapping {
            keys: vec!["tenant_id".into(), "account_id".into()],
            ..Mapping::default()
        };
        let both = json!({"account_id":"A1001", "tenant_id":"shop42"});
        assert_eq!(
            m.redis_key("balance:", &both).unwrap(),
            "balance:shop42:A1001"
        );
        m.keys.reverse();
        assert_eq!(
            m.redis_key("balance:", &both).unwrap(),
            "balance:A1001:shop42"
        );
        for malformed in [
            json!({"tenant_id":"shop42"}),
            json!({"tenant_id":"shop42","other":"A1001"}),
            json!({"tenant_id":"shop42","account_id":"A1001","extra":"B"}),
            json!({"tenant_id":"shop42","account_id":1}),
            json!({"tenant_id":"","account_id":"A1001"}),
            json!({"tenant_id":"shop42","account_id":"a:b"}),
        ] {
            assert_eq!(
                m.redis_key("balance:", &malformed).unwrap_err().code,
                "E_BINDING"
            );
        }
        m.keys.truncate(1);
        assert_eq!(
            m.redis_key("balance:", &json!({"account_id":"a:b"}))
                .unwrap(),
            "balance:a:b"
        );
    }

    #[test]
    fn redis_defers_environment_resolution_but_validates_prefix_and_literal_url() {
        let mut config = missing_url("redis");
        config.default_schema = None;
        config.key_prefix = Some("device_risk:".into());
        let source = Source::open(config.clone()).unwrap();
        assert!(!source.db.initialized());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert!(matches!(runtime.block_on(source.database()), Err(e) if e.code == "E_BINDING"));
        assert!(!source.db.initialized());
        config.key_prefix = Some("invalid".into());
        assert!(Source::open(config.clone()).is_err());
        config.key_prefix = Some("valid:".into());
        config.url = "http://localhost".into();
        assert!(Source::open(config).is_err());
    }

    #[test]
    fn all_sql_drivers_defer_environment_resolution_but_validate_structure() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for driver in ["sqlite", "mysql", "postgres", "risingwave", "clickhouse"] {
            let source = Source::open(missing_url(driver)).unwrap();
            assert!(!source.db.initialized());
            let e = runtime
                .block_on(source.query("SELECT 1", vec![]))
                .unwrap_err();
            assert_eq!(e.code, "E_BINDING");
            assert!(!source.db.initialized());
            let mut bad = missing_url(driver);
            bad.default_schema = Some("bad schema".into());
            assert!(Source::open(bad).is_err());
            let mut bad = missing_url(driver);
            bad.url = "${URL}/db".into();
            assert!(Source::open(bad).is_err());
        }
    }

    #[test]
    fn sql_lookup_limit_applies_to_the_resolved_column_only() {
        for driver in ["sqlite", "mysql", "postgres", "risingwave", "clickhouse"] {
            let config = missing_url(driver);
            let access = |id: &str, field: Option<&str>| {
                let mut d = json!({"from":"reports","lookup":{"equals":{"id":1}}});
                if let Some(name) = field {
                    d["lookup"]["field"] = json!(name);
                }
                config.sql_access("lookup", id, &d, None)
            };
            let max = "x".repeat(63);
            let long = "x".repeat(64);
            for field in [None, Some(max.as_str())] {
                assert!(access(&max, field).unwrap().1.contains(&max));
            }
            for field in [None, Some(long.as_str())] {
                assert_eq!(access(&long, field).unwrap_err().code, "E_BINDING");
            }
            assert_eq!(access("short", Some(&long)).unwrap_err().code, "E_BINDING");
            assert!(access(&long, Some("score")).unwrap().1.contains("score"));
        }
    }

    #[test]
    fn only_mysql_can_use_the_url_database_for_unqualified_tables() {
        for driver in ["mysql", "postgres", "risingwave"] {
            let mut config = missing_url(driver);
            config.default_schema = None;
            let d = json!({"from":"reports","lookup":{"equals":{"id":1}}});
            assert_eq!(
                config.sql_access("lookup", "score", &d, None).is_ok(),
                driver == "mysql"
            );
        }
    }
}
