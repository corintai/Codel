//! Atomic State with typed keys, optimistic revisions and persistent commit receipts.
use super::*;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::path::PathBuf;

struct OpenSqlite {
    db: Connection,
    canonical_path: PathBuf,
    instance_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sqlite {
    #[serde(default)]
    pub path: PathBuf,
    busy_timeout_ms: Option<u32>,
    #[serde(skip)]
    connection: Mutex<Option<OpenSqlite>>,
}
fn db_error(_: rusqlite::Error) -> Error {
    err("E_PROVIDER", "state storage unavailable")
}
fn conflict() -> Error {
    err("E_STATE_CONFLICT", "state baseline changed")
}
fn get(db: &Connection, scope: &str, id: &str, key: &V) -> Result<V> {
    let raw: Option<String> = db
        .query_row(
            "SELECT entry FROM codel_state WHERE scope=? AND name=? AND entity=?",
            params![scope, id, key.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    match raw {
        None => Ok(json!({"found":false})),
        Some(v) => serde_json::from_str(&v).map_err(|_| invalid()),
    }
}
pub(super) enum Store {
    Local(Sqlite),
    Remote(Box<codel_connectors::RemoteStore>),
}
impl Store {
    pub fn prepare(&mut self, base: &Path) -> Result<()> {
        match self {
            Self::Local(s) => {
                if s.busy_timeout_ms.is_some_and(|ms| ms > 120000) {
                    return Err(invalid());
                }
                s.path = base.join(resolve_config_value(s.path.to_str().ok_or_else(invalid)?)?);
                Ok(())
            }
            Self::Remote(remote) => {
                let _entered = executor()?.enter();
                remote.open()
            }
        }
    }
    pub fn forget(&self, scope: &str, tx: &str) -> Result<()> {
        match self {
            Self::Remote(remote) => wait(
                Instant::now() + Duration::from_secs(2),
                remote.forget(scope, tx),
            ),
            Self::Local(s) => {
                let guard = s.connection.lock().map_err(|_| invalid())?;
                let open = guard.as_ref().ok_or_else(invalid)?;
                open.db
                    .execute(
                        "DELETE FROM codel_receipt WHERE scope=? AND txid=?",
                        params![scope, tx],
                    )
                    .map_err(db_error)?;
                Ok(())
            }
        }
    }
    pub fn destination(&self) -> String {
        match self {
            Self::Local(s) => format!("sqlite:{}", s.path.display()),
            Self::Remote(remote) => remote.destination(),
        }
    }
    pub fn run(
        &self,
        scope: &str,
        c: &Call,
        id: Option<&str>,
        status: bool,
        until: Instant,
    ) -> Result<V> {
        match self {
            Self::Local(s) => s.run(scope, c, id, status, until),
            Self::Remote(remote) => wait(until, remote.run(scope, c, id, status)).map_err(|e| {
                if c.kind == "commit" && e.code == "E_EXECUTION_LIMIT" {
                    err("E_STATE_COMMIT", "unknown commit outcome")
                } else {
                    e
                }
            }),
        }
    }
}
impl Sqlite {
    fn open_locked(
        &self,
        timeout: Duration,
        before: impl Fn(rusqlite::Error) -> Error,
    ) -> Result<OpenSqlite> {
        let canonical_path = self
            .path
            .canonicalize()
            .unwrap_or_else(|_| self.path.clone());
        let db = Connection::open(&canonical_path).map_err(&before)?;
        let canonical_path = canonical_path.canonicalize().unwrap_or(canonical_path);
        db.busy_timeout(timeout).map_err(&before)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS codel_state(
                scope TEXT, name TEXT, entity TEXT, entry TEXT NOT NULL, PRIMARY KEY(scope,name,entity));
             CREATE TABLE IF NOT EXISTS codel_receipt(
                scope TEXT, txid TEXT, digest TEXT NOT NULL, status TEXT NOT NULL, PRIMARY KEY(scope,txid));
             CREATE TABLE IF NOT EXISTS codel_state_meta(
                key TEXT PRIMARY KEY, value TEXT NOT NULL);"
        )
        .map_err(&before)?;
        let instance_id = match db
            .query_row(
                "SELECT value FROM codel_state_meta WHERE key='instance_id'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(&before)?
        {
            Some(id) => id,
            None => {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let nanos = SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                let seed = format!(
                    "{}:{}:{}:{seq}",
                    canonical_path.display(),
                    std::process::id(),
                    nanos
                );
                let generated = format!("{:x}", Sha256::digest(seed.as_bytes()));
                db.execute(
                    "INSERT OR IGNORE INTO codel_state_meta(key, value) VALUES ('instance_id', ?)",
                    params![&generated],
                )
                .map_err(&before)?;
                db.query_row(
                    "SELECT value FROM codel_state_meta WHERE key='instance_id'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .map_err(before)?
            }
        };
        Ok(OpenSqlite {
            db,
            canonical_path,
            instance_id,
        })
    }

    pub fn identity(&self) -> Result<String> {
        if self.path.as_os_str().is_empty()
            || self.path.ends_with(":memory:")
            || self.path.to_string_lossy().starts_with("file:")
        {
            return Err(err(
                "E_BINDING",
                "dispatch requires a persistent State store",
            ));
        }
        let mut guard = self.connection.lock().map_err(|_| invalid())?;
        if guard.is_none() {
            let timeout = Duration::from_millis(u64::from(self.busy_timeout_ms.unwrap_or(5000)));
            let open =
                self.open_locked(timeout, |_| err("E_BINDING", "unavailable State database"))?;
            *guard = Some(open);
        }
        let open = guard.as_ref().ok_or_else(invalid)?;
        let path = open.canonical_path.to_str().ok_or_else(invalid)?;
        Ok(format!("sqlite:{path}#{}", open.instance_id))
    }

    pub fn run(
        &self,
        scope: &str,
        c: &Call,
        txid: Option<&str>,
        status: bool,
        until: Instant,
    ) -> Result<V> {
        // Only pre-transaction failures are known to have applied no mutation.
        let before = |e| {
            if c.kind == "commit" && !status {
                err("E_PROVIDER_BUSY", "SQLite transaction did not start")
            } else {
                db_error(e)
            }
        };
        let timeout = || {
            Duration::from_millis(u64::from(self.busy_timeout_ms.unwrap_or(5000)))
                .min(until.saturating_duration_since(Instant::now()))
        };
        let mut guard = self.connection.lock().map_err(|_| invalid())?;
        if guard.is_none() {
            *guard = Some(self.open_locked(timeout(), before)?);
        }
        let db = &mut guard.as_mut().ok_or_else(invalid)?.db;
        if Instant::now() >= until {
            return Err(err("E_EXECUTION_LIMIT", "decision deadline"));
        }
        db.busy_timeout(timeout()).map_err(before)?;
        if c.kind == "state" {
            return get(db, scope, &c.id, &c.args);
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(before)?;
        if Instant::now() >= until {
            return Err(err("E_EXECUTION_LIMIT", "decision deadline"));
        }
        let digest = format!("{:x}", Sha256::digest(c.args.to_string()));
        if let Some(id) = txid {
            let prior: Option<(String, String)> = tx
                .query_row(
                    "SELECT digest,status FROM codel_receipt WHERE scope=? AND txid=?",
                    params![scope, id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(db_error)?;
            if let Some((hash, outcome)) = prior {
                if hash != digest {
                    return Err(conflict());
                }
                if status {
                    return Ok(json!({"transaction_id":id,"status":outcome}));
                }
                return if outcome == "committed" {
                    Ok(json!({"committed":true}))
                } else {
                    Err(conflict())
                };
            }
            if status {
                return Ok(json!({"transaction_id":id,"status":"unknown"}));
            }
        }
        if status || c.kind != "commit" {
            return Err(invalid());
        }
        let batch = c
            .args
            .as_array()
            .filter(|xs| !xs.is_empty())
            .ok_or_else(invalid)?;
        let mut changes = BTreeMap::new();
        for row in batch {
            let name = row["id"].as_str().ok_or_else(invalid)?;
            let key = &row["key"];
            let prior = get(&tx, scope, name, key)?;
            if prior != row["baseline"] {
                if let Some(id) = txid {
                    tx.execute(
                        "INSERT INTO codel_receipt VALUES(?,?,?,'rejected')",
                        params![scope, id, digest],
                    )
                    .map_err(db_error)?;
                    tx.commit().map_err(db_error)?;
                }
                return Err(conflict());
            }
            let rev = prior["revision"]
                .as_u64()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(invalid)?;
            let next = json!({"found":true,"value":row["value"],"revision":rev});
            if changes.insert((name, key.to_string()), next).is_some() {
                return Err(conflict());
            }
        }
        for ((name, key), value) in changes {
            tx.execute(
                "INSERT OR REPLACE INTO codel_state VALUES(?,?,?,?)",
                params![scope, name, key, value.to_string()],
            )
            .map_err(db_error)?;
        }
        if let Some(id) = txid {
            tx.execute(
                "INSERT INTO codel_receipt VALUES(?,?,?,'committed')",
                params![scope, id, digest],
            )
            .map_err(db_error)?;
        }
        tx.commit()
            .map_err(|_| err("E_STATE_COMMIT", "unknown commit outcome"))?;
        Ok(json!({"committed":true}))
    }
}
