use super::*;
use codel_engine::Call;
use codel_lang::json;
use serde::Deserialize;
use sqlx::{Column, Row, TypeInfo, ValueRef};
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    driver: String,
    url_env: String,
    #[serde(default = "default_pool")]
    pool_size: u32,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
    default_schema: Option<String>,
    key_prefix: Option<String>,
    #[serde(default)]
    shared: bool,
    tenant_column: Option<String>,
    #[serde(default)]
    scope: BTreeMap<String, V>,
    resources: BTreeMap<String, Mapping>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    table: Option<String>,
    field: Option<String>,
    #[serde(default)]
    keys: Vec<String>,
    visible_at: Option<String>,
    watermark: Option<String>,
    source_revision: Option<String>,
    found: Option<String>,
    #[serde(default)]
    current: bool,
    #[serde(default)]
    cache_ttl_seconds: u64,
    #[serde(default)]
    json: bool,
}
enum Database {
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
    // Per binding and per Runtime. Only authoritative positive Lookup observations are reusable.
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
    // Lazy pools let normal query failures reach the language's recovery rules.
    pub fn open(config: Config) -> Result<Self> {
        let url = environment(&config.url_env)?;
        let size = config.pool_size;
        if !(1..=256).contains(&size)
            || !(1..=120000).contains(&config.timeout_ms)
            || config.resources.is_empty()
        {
            return Err(invalid());
        }
        let db = match config.driver.as_str() {
            "risingwave" | "postgres" => Database::Pg(
                sqlx::postgres::PgPoolOptions::new()
                    .max_connections(size)
                    .connect_lazy(&url)
                    .map_err(|_| invalid())?,
            ),
            "mysql" => Database::MySql(
                sqlx::mysql::MySqlPoolOptions::new()
                    .max_connections(size)
                    .connect_lazy(&url)
                    .map_err(|_| invalid())?,
            ),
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
        };
        if matches!(db, Database::Redis(_)) {
            let prefix = config
                .key_prefix
                .as_deref()
                .and_then(|p| p.strip_suffix(':'))
                .ok_or_else(invalid)?;
            identifier(prefix)?;
            if prefix == "codel" || config.tenant_column.is_some() {
                return Err(invalid());
            }
        } else if config.key_prefix.is_some() {
            return Err(invalid());
        }
        if let Some(column) = &config.tenant_column {
            if config.shared || !config.scope.contains_key(column) {
                return Err(invalid());
            }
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
        for (id, m) in &config.resources {
            if id.trim().is_empty()
                || m.current == m.visible_at.is_some()
                || m.watermark.is_some() != m.source_revision.is_some()
                || m.current && m.watermark.is_some()
            {
                return Err(invalid());
            }
            if matches!(db, Database::Redis(_)) {
                if !m.current
                    || !config.scope.is_empty()
                    || m.table.is_some()
                    || !m.keys.is_empty()
                    || m.found.is_some()
                {
                    return Err(invalid());
                }
                continue;
            }
            let table = m.table.as_deref().ok_or_else(invalid)?;
            let names: Vec<_> = table.split('.').collect();
            if names.len() > 2 || names.len() == 1 && config.default_schema.is_none() {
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
                || m.keys.iter().any(|k| config.scope.contains_key(k))
            {
                return Err(invalid());
            }
            identifier(m.field.as_deref().unwrap_or(id))?;
        }
        Ok(Self {
            db,
            config,
            cache: Mutex::default(),
            lists: Mutex::default(),
        })
    }
    pub fn check_tenant(&self, tenant: &str) -> Result<()> {
        if self.config.shared {
            return Ok(());
        }
        let matches = match self.config.key_prefix.as_deref() {
            Some(prefix) => prefix.strip_suffix(':') == Some(tenant),
            None => {
                self.config
                    .scope
                    .get(self.config.tenant_column.as_deref().unwrap_or("tenant_id"))
                    .and_then(V::as_str)
                    == Some(tenant)
            }
        };
        if !matches {
            return Err(err("E_BINDING", "datasource scope does not match tenant"));
        }
        Ok(())
    }
    pub fn check(&self, kind: &str, id: &str, d: &V, strict: bool) -> Result<()> {
        let m = self.config.resources.get(id).ok_or_else(invalid)?;
        let lookup = &d["lookup"];
        if strict && (m.watermark.is_none() || m.cache_ttl_seconds > 0) {
            return Err(invalid());
        }
        if matches!(self.db, Database::Redis(_)) {
            if kind != "lookup"
                || !matches!(lookup["method"].as_str(), Some("GET" | "HGET"))
                || (lookup["method"] == "HGET"
                    && m.field.as_deref().unwrap_or(id) != lookup["field"].as_str().unwrap_or(id))
            {
                return Err(invalid());
            }
            return Ok(());
        }
        let valid = match kind {
            "lookup" => {
                lookup["method"] == "SELECT"
                    && lookup["table"].as_str() == m.table.as_deref()
                    && lookup["field"].as_str().unwrap_or(id) == m.field.as_deref().unwrap_or(id)
                    && lookup["query_key"].as_object().is_some_and(|obj| {
                        obj.len() == m.keys.len() && m.keys.iter().all(|k| obj.contains_key(k))
                    })
            }
            "feature" => m.keys.len() == 1 && d["dimension"] == m.keys[0] && m.found.is_none(),
            "list" => m.keys.is_empty() && m.found.is_none(),
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    pub fn reset_cache(&mut self) {
        self.cache = Mutex::default();
        self.lists = Mutex::default();
    }
    pub async fn read(&self, c: &Call, strict: bool, started: std::time::SystemTime) -> Result<V> {
        self.check(&c.kind, &c.id, &c.declaration, strict)?;
        let m = &self.config.resources[&c.id];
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
            return self.list(c, m).await;
        }
        // Snapshot keys include the cutoff. A later historical request may see
        // a different version, even if the cached response is still recent.
        let cache_key = (m.cache_ttl_seconds > 0 && c.kind == "lookup" && !strict).then(|| {
            json!([
                c.id,
                c.declaration["lookup"]["method"],
                c.args,
                (!m.current).then_some(c.as_of)
            ])
            .to_string()
        });
        if let Some(key) = &cache_key {
            let guard = self.cache.lock().map_err(|_| invalid())?;
            if let Some((expiry, value)) = guard.get(key) {
                if *expiry > Instant::now() {
                    return Ok(value.clone());
                }
            }
        }
        let result = tokio::time::timeout(
            Duration::from_millis(self.config.timeout_ms),
            self.fetch(c, m, strict),
        )
        .await
        .map_err(|_| err("E_TIMEOUT", "datasource timeout"))??;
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
    async fn list(&self, c: &Call, m: &Mapping) -> Result<V> {
        let mode = c.declaration["match_type"].as_str().unwrap_or("EXACT");
        let cutoff = (!m.current).then_some(c.as_of);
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
            self.fetch(c, m, false),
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
    async fn fetch(&self, c: &Call, m: &Mapping, strict: bool) -> Result<V> {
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
            if c.declaration["lookup"]["method"] == "HGET" {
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
        let q = if matches!(
            self.db,
            Database::Sqlite(_) | Database::MySql(_) | Database::ClickHouse(..)
        ) {
            '`'
        } else {
            '"'
        };
        let quote = |s: &str| format!("{q}{s}{q}");
        let table = m.table.as_deref().ok_or_else(invalid)?;
        let (schema, name) = table.split_once('.').unwrap_or((
            self.config.default_schema.as_deref().unwrap_or_default(),
            table,
        ));
        let mut columns = vec![quote(m.field.as_deref().unwrap_or(&c.id))];
        if let Some(vis) = &m.visible_at {
            columns.push(quote(vis));
        }
        if strict {
            columns.push(quote(m.watermark.as_deref().ok_or_else(invalid)?));
            columns.push(quote(m.source_revision.as_deref().ok_or_else(invalid)?));
        }
        if let Some(found) = &m.found {
            columns.push(quote(found));
        }
        let mut values = Vec::new();
        let mut clauses = Vec::new();
        let mut parameter = |column: &str, op: &str, v: V| -> Result<()> {
            let t = match &v {
                V::Number(n) if n.is_i64() => "Int64",
                V::Number(_) => "Float64",
                V::String(_) => "String",
                V::Bool(_) => "Bool",
                _ => return Err(invalid()),
            };
            values.push(v);
            let placeholder = match self.db {
                Database::Pg(_) => format!("${}", values.len()),
                Database::ClickHouse(..) => format!("{{p{}:{t}}}", values.len()),
                _ => "?".into(),
            };
            clauses.push(format!("{} {op} {placeholder}", quote(column)));
            Ok(())
        };
        for key in &m.keys {
            parameter(
                key,
                "=",
                if c.kind == "feature" {
                    c.args["dimension"].clone()
                } else {
                    c.args["key"][key].clone()
                },
            )?;
        }
        for (key, v) in &self.config.scope {
            parameter(key, "=", v.clone())?;
        }
        if let Some(vis) = &m.visible_at {
            parameter(vis, "<=", json!(c.as_of))?;
        }
        let mut sql = format!(
            "SELECT {} FROM {}.{}",
            columns.join(","),
            quote(schema),
            quote(name)
        );
        if !clauses.is_empty() {
            sql.push_str(&format!(" WHERE {}", clauses.join(" AND ")));
        }
        if let Some(vis) = &m.visible_at {
            sql.push_str(&format!(" ORDER BY {} DESC", quote(vis)));
        }
        sql.push_str(" LIMIT 2");
        let rows = self.query(&sql, values).await?;
        if rows.len() > 2 || rows.iter().any(|r| r.len() != columns.len()) {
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
