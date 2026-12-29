//! Persistent, transaction-scoped State. Both backends compare the observed
//! baseline before publishing the entire write set and its recovery receipt.
use super::*;
use codel_engine::Call;
#[cfg(any(feature = "postgres", feature = "redis"))]
use codel_lang::json;
use serde::Deserialize;
#[cfg(any(feature = "postgres", feature = "redis"))]
use sha2::{Digest, Sha256};
#[cfg(any(feature = "postgres", feature = "redis"))]
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteStore {
    driver: String,
    url: String,
    namespace: String,
    #[cfg(any(feature = "postgres", feature = "redis"))]
    #[serde(skip)]
    db: Option<Backend>,
    #[serde(skip)]
    destination: String,
}
#[cfg(any(feature = "postgres", feature = "redis"))]
enum Backend {
    #[cfg(feature = "postgres")]
    Postgres(sqlx::PgPool, tokio::sync::OnceCell<()>),
    #[cfg(feature = "redis")]
    Redis(redis::Client),
}
#[cfg(any(feature = "postgres", feature = "redis"))]
fn failure() -> Error {
    err("E_STATE_COMMIT", "state transaction could not be confirmed")
}
#[cfg(any(feature = "postgres", feature = "redis"))]
fn conflict() -> Error {
    err("E_STATE_CONFLICT", "state baseline changed")
}
#[cfg(any(feature = "postgres", feature = "redis"))]
fn digest(v: &str) -> String {
    format!("{:x}", Sha256::digest(v.as_bytes()))
}
#[cfg(any(feature = "postgres", feature = "redis"))]
fn key(name: &str, v: &V) -> String {
    digest(&json!([name, v]).to_string())
}

#[cfg(any(feature = "postgres", feature = "redis"))]
struct Batch {
    // Each key appears once. A missing value is represented by the empty string.
    changes: BTreeMap<String, (String, String, String)>,
    receipt: String,
    fingerprint: String,
}
#[cfg(any(feature = "postgres", feature = "redis"))]
impl Batch {
    fn new(c: &Call, id: Option<&str>) -> Result<Self> {
        let mut changes = BTreeMap::new();
        for row in c
            .args
            .as_array()
            .filter(|rows| !rows.is_empty())
            .ok_or_else(invalid)?
        {
            let name = row["id"].as_str().ok_or_else(invalid)?;
            let baseline = &row["baseline"];
            let (expected, legacy, revision) = match baseline["found"].as_bool() {
                Some(false) => (String::new(), String::new(), 0),
                Some(true) => {
                    let revision = baseline["revision"].as_u64().ok_or_else(invalid)?;
                    // Older preserve_order builds emitted found, value, revision.
                    // Compare either spelling as bytes so Redis never rounds a number.
                    let mut sorted = baseline.clone();
                    sorted.sort_all_objects();
                    let legacy = if baseline
                        .as_object()
                        .is_some_and(|m| m.len() == 3 && m.contains_key("value"))
                    {
                        format!(
                            r#"{{"found":true,"value":{},"revision":{revision}}}"#,
                            baseline["value"]
                        )
                    } else {
                        sorted.to_string()
                    };
                    (sorted.to_string(), legacy, revision)
                }
                _ => return Err(invalid()),
            };
            let mut next = json!({"found":true,"value":row["value"],"revision":revision.checked_add(1).ok_or_else(invalid)?});
            next.sort_all_objects();
            if changes
                .insert(key(name, &row["key"]), (expected, legacy, next.to_string()))
                .is_some()
            {
                return Err(conflict());
            }
        }
        Ok(Self {
            changes,
            receipt: id
                .map(|id| format!("tx:{}", digest(id)))
                .unwrap_or_default(),
            fingerprint: digest(&c.args.to_string()),
        })
    }
    fn reply(&self, value: &str, id: Option<&str>, status: bool) -> Result<V> {
        let outcome = if value.is_empty() && status {
            "unknown"
        } else if value == format!("committed:{}", self.fingerprint) {
            "committed"
        } else if value == format!("rejected:{}", self.fingerprint) {
            "rejected"
        } else {
            return Err(failure());
        };
        if status {
            return Ok(json!({"transaction_id":id,"status":outcome}));
        }
        if outcome == "committed" {
            Ok(json!({"committed":true}))
        } else {
            Err(conflict())
        }
    }
}

// Compare opaque bytes. Lua conversion of JSON numbers would lose numeric identity.
#[cfg(feature = "redis")]
const REDIS_BATCH: &str = r#"
local receipt = ARGV[1]
if receipt ~= '' then
  local prior = redis.call('HGET', KEYS[1], receipt)
  if prior then return prior end
end
if ARGV[3] == 'status' then return '' end
local updates = {}
local result = 'committed:' .. ARGV[2]
for i=4,#ARGV,4 do
  local value = redis.call('HGET', KEYS[1], ARGV[i]) or ''
  if value ~= ARGV[i+1] and value ~= ARGV[i+2] then
    result = 'rejected:' .. ARGV[2]
    updates = {}
    break
  end
  table.insert(updates, ARGV[i])
  table.insert(updates, ARGV[i+3])
end
if receipt ~= '' then
  table.insert(updates, receipt)
  table.insert(updates, result)
end
if #updates>0 then redis.call('HSET', KEYS[1], unpack(updates)) end
return result
"#;
#[cfg(feature = "postgres")]
const GET: &str = "SELECT v FROM codel_kv WHERE scope=$1 AND k=$2";
#[cfg(feature = "postgres")]
const PUT: &str = "INSERT INTO codel_kv(scope,k,v) VALUES($1,$2,$3)
                   ON CONFLICT(scope,k) DO UPDATE SET v=excluded.v";
impl RemoteStore {
    pub fn check_connector(&self) -> Result<()> {
        require(&self.driver)
    }
    pub fn validate(&self) -> Result<()> {
        if self.namespace.trim().is_empty()
            || self.url.trim().is_empty()
            || !matches!(self.driver.as_str(), "redis" | "postgres")
        {
            return Err(invalid());
        }
        config_env_key(&self.url)?;
        Ok(())
    }
    #[cfg(not(any(feature = "redis", feature = "postgres")))]
    pub fn open(&mut self) -> Result<()> {
        self.check_connector()
    }
    #[cfg(not(any(feature = "redis", feature = "postgres")))]
    pub async fn run(&self, _: &str, _: &Call, _: Option<&str>, _: bool) -> Result<V> {
        Err(disabled(&self.driver))
    }
    #[cfg(not(any(feature = "redis", feature = "postgres")))]
    pub async fn forget(&self, _: &str, _: &str) -> Result<()> {
        Err(disabled(&self.driver))
    }

    #[cfg(any(feature = "postgres", feature = "redis"))]
    pub fn open(&mut self) -> Result<()> {
        self.check_connector()?;
        if self.namespace.trim().is_empty() {
            return Err(invalid());
        }
        let url = resolve_config_value(&self.url)?;
        self.destination = digest(&json!([self.driver, url, self.namespace]).to_string());
        self.db = Some(match self.driver.as_str() {
            #[cfg(feature = "redis")]
            "redis" => Backend::Redis(redis::Client::open(url).map_err(|_| invalid())?),
            #[cfg(feature = "postgres")]
            "postgres" => Backend::Postgres(
                sqlx::postgres::PgPoolOptions::new()
                    .max_connections(8)
                    .connect_lazy(&url)
                    .map_err(|_| invalid())?,
                tokio::sync::OnceCell::new(),
            ),
            _ => return Err(invalid()),
        });
        Ok(())
    }
    pub fn destination(&self) -> String {
        self.destination.clone()
    }
    #[cfg(any(feature = "postgres", feature = "redis"))]
    fn scope_key(&self, scope: &str) -> String {
        format!(
            "codel:{}",
            digest(&json!([self.namespace, scope]).to_string())
        )
    }
    #[cfg(any(feature = "postgres", feature = "redis"))]
    pub async fn forget(&self, scope: &str, tx: &str) -> Result<()> {
        self.check_connector()?;
        let scope = self.scope_key(scope);
        let key = format!("tx:{}", digest(tx));
        match self.db.as_ref().ok_or_else(invalid)? {
            #[cfg(feature = "postgres")]
            Backend::Postgres(pool, _) => {
                sqlx::query("DELETE FROM codel_kv WHERE scope=$1 AND k=$2")
                    .bind(scope)
                    .bind(key)
                    .execute(pool)
                    .await
                    .map_err(|_| unavailable())?;
            }
            #[cfg(feature = "redis")]
            Backend::Redis(client) => {
                let mut conn = client
                    .get_multiplexed_async_connection()
                    .await
                    .map_err(|_| unavailable())?;
                redis::cmd("HDEL")
                    .arg(scope)
                    .arg(key)
                    .query_async::<i64>(&mut conn)
                    .await
                    .map_err(|_| unavailable())?;
            }
        }
        Ok(())
    }
    #[cfg(any(feature = "postgres", feature = "redis"))]
    pub async fn run(&self, scope: &str, c: &Call, id: Option<&str>, status: bool) -> Result<V> {
        self.check_connector()?;
        let scope = self.scope_key(scope);
        let db = self.db.as_ref().ok_or_else(invalid)?;
        #[cfg(feature = "postgres")]
        #[allow(irrefutable_let_patterns)]
        if let Backend::Postgres(pool, ready) = db {
            ready
                .get_or_try_init(|| async {
                    sqlx::query(
                        "CREATE TABLE IF NOT EXISTS codel_kv(
                    scope TEXT, k TEXT, v TEXT NOT NULL, PRIMARY KEY(scope,k))",
                    )
                    .execute(pool)
                    .await
                    .map_err(|_| unavailable())?;
                    Ok::<_, Error>(())
                })
                .await?;
        }
        if c.kind == "state" {
            let k = key(&c.id, &c.args);
            let value: Option<String> = match db {
                #[cfg(feature = "postgres")]
                Backend::Postgres(pool, _) => sqlx::query_scalar(GET)
                    .bind(&scope)
                    .bind(k)
                    .fetch_optional(pool)
                    .await
                    .map_err(|_| unavailable())?,
                #[cfg(feature = "redis")]
                Backend::Redis(client) => {
                    let mut conn = client
                        .get_multiplexed_async_connection()
                        .await
                        .map_err(|_| unavailable())?;
                    redis::cmd("HGET")
                        .arg(&scope)
                        .arg(k)
                        .query_async(&mut conn)
                        .await
                        .map_err(|_| unavailable())?
                }
            };
            return match value {
                Some(v) => serde_json::from_str(&v).map_err(|_| invalid()),
                None => Ok(json!({"found":false})),
            };
        }
        let batch = Batch::new(c, id)?;
        let result = match db {
            #[cfg(feature = "redis")]
            Backend::Redis(client) => {
                let mut conn = client
                    .get_multiplexed_async_connection()
                    .await
                    .map_err(|_| failure())?;
                let mut script = redis::cmd("EVAL");
                script
                    .arg(REDIS_BATCH)
                    .arg(1)
                    .arg(&scope)
                    .arg(&batch.receipt)
                    .arg(&batch.fingerprint)
                    .arg(if status { "status" } else { "commit" });
                for (k, (old, legacy, new)) in &batch.changes {
                    script.arg(k).arg(old).arg(legacy).arg(new);
                }
                script
                    .query_async::<String>(&mut conn)
                    .await
                    .map_err(|_| failure())?
            }
            #[cfg(feature = "postgres")]
            Backend::Postgres(pool, _) => {
                let mut tx = pool.begin().await.map_err(|_| failure())?;
                // Serialize the absence check as well as updates to existing rows.
                sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
                    .bind(&scope)
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| failure())?;
                if !batch.receipt.is_empty() {
                    let prior: Option<String> = sqlx::query_scalar(GET)
                        .bind(&scope)
                        .bind(&batch.receipt)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(|_| failure())?;
                    if prior.is_some() || status {
                        return batch.reply(&prior.unwrap_or_default(), id, status);
                    }
                }
                let mut success = true;
                for (k, (expected, legacy, _)) in &batch.changes {
                    let current: Option<String> = sqlx::query_scalar(GET)
                        .bind(&scope)
                        .bind(k)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(|_| failure())?;
                    let current = current.unwrap_or_default();
                    if &current != expected && &current != legacy {
                        success = false;
                        break;
                    }
                }
                if success {
                    for (k, (_, _, next)) in &batch.changes {
                        sqlx::query(PUT)
                            .bind(&scope)
                            .bind(k)
                            .bind(next)
                            .execute(&mut *tx)
                            .await
                            .map_err(|_| failure())?;
                    }
                }
                let outcome = format!(
                    "{}:{}",
                    if success { "committed" } else { "rejected" },
                    batch.fingerprint
                );
                if !batch.receipt.is_empty() {
                    sqlx::query(PUT)
                        .bind(&scope)
                        .bind(&batch.receipt)
                        .bind(&outcome)
                        .execute(&mut *tx)
                        .await
                        .map_err(|_| failure())?;
                }
                tx.commit().await.map_err(|_| failure())?;
                outcome
            }
        };
        batch.reply(&result, id, status)
    }
}
