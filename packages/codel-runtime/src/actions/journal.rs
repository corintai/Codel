//! Persist the tentative decision *and* original CAS batch before any State
//! mutation. The State provider owns the commit receipt, SQLite owns delivery.
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::fs::File;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(super) enum Phase {
    Evaluating,
    Prepared,
    Rejected,
    Committed,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    // A retry of a pre-upgrade delivery must reproduce its original wire body.
    #[serde(default)]
    pub include_execution_id: bool,
    // Pre-ID journals replay unchanged. Recovery is not a new execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    pub request_hash: String,
    pub namespace: String,
    pub phase: Phase,
    pub decision: V,
    pub commit: Option<Call>,
    pub state_destination: Option<String>,
    pub receipts: Vec<Receipt>,
    pub failure: Option<Error>,
}

impl Entry {
    // Keep the historical SQLite column name for existing journals. Standalone
    // executions use their execution ID directly as the private storage key.
    pub fn key(&self) -> Result<&str> {
        self.request_id
            .as_deref()
            .or(self.execution_id.as_deref())
            .ok_or_else(invalid)
    }
    pub fn done(&self) -> bool {
        self.phase == Phase::Committed
            && self.receipts.iter().all(|r| r.status == Status::Succeeded)
    }
    pub fn report(&self) -> V {
        let mut report = json!({"phase":self.phase,"complete":self.done()});
        if let Some(id) = &self.request_id {
            report["request_id"] = json!(id);
        }
        if let Some(id) = &self.execution_id {
            report["execution_id"] = json!(id);
        }
        if self.phase == Phase::Committed {
            report["state_committed"] = json!(self.commit.is_some());
            report["decision"] = self.decision.clone();
            report["dispatch_receipts"] = json!(self.receipts);
        }
        if let Some(failure) = &self.failure {
            report["failure"] = json!(failure);
        }
        report
    }
}

fn unavailable(_: impl std::fmt::Display) -> Error {
    err(
        "E_ACTION_JOURNAL",
        "cannot read or persist delivery journal",
    )
}

pub(super) struct Journal {
    db: Connection,
    // Interprocess exclusion throughout evaluation, commit, delivery and recovery.
    // A process crash releases the lock. The durable phase drives the next attempt.
    _lock: Option<File>,
}

impl Journal {
    pub fn open(path: &Path, write: bool) -> Result<Self> {
        if path.as_os_str().is_empty()
            || path == Path::new(":memory:")
            || path.to_string_lossy().starts_with("file:")
        {
            return Err(invalid());
        }
        let canonical = {
            let abs = std::path::absolute(path).map_err(unavailable)?;
            let parent = abs
                .parent()
                .ok_or_else(|| unavailable("missing journal parent"))?;
            let name = abs
                .file_name()
                .ok_or_else(|| unavailable("missing journal filename"))?;
            let dir = parent.canonicalize().map_err(unavailable)?;
            let candidate = dir.join(name);
            candidate.canonicalize().unwrap_or(candidate)
        };
        let path = canonical.as_path();
        let lock = if write {
            let mut lock_path = path.as_os_str().to_owned();
            lock_path.push(".lock");
            let mut options = File::options();
            options.create(true).truncate(false).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let f = options.open(lock_path).map_err(unavailable)?;
            f.try_lock()
                .map_err(|_| err("E_ACTION_BUSY", "delivery journal already in use"))?;
            Some(f)
        } else {
            None
        };
        let db = if write {
            let mut options = File::options();
            options.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(path).map_err(unavailable)?;
            let mut db = Connection::open(path).map_err(unavailable)?;
            db.busy_timeout(Duration::from_millis(5000))
                .map_err(unavailable)?;
            db.execute_batch(
                "PRAGMA synchronous=FULL;
                CREATE TABLE IF NOT EXISTS codel_dispatch (
                  request_id TEXT PRIMARY KEY, pending INTEGER NOT NULL, data TEXT NOT NULL
                )",
            )
            .map_err(unavailable)?;
            // Upgrade the private storage key in place. Never re-key a prepared
            // batch or receipt, even if a caller changes its ID convention.
            if db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('codel_dispatch') WHERE name='id')",
                [], |row| row.get::<_, bool>(0),
            ).map_err(unavailable)? {
                let tx = db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .map_err(unavailable)?;
                let invalid_rows: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM codel_dispatch
                       WHERE json_extract(data,'$.id') IS NOT id
                          OR json_type(data,'$.request_id') IS NOT NULL)",
                    [],
                    |row| row.get(0),
                ).map_err(unavailable)?;
                if invalid_rows {
                    return Err(unavailable("inconsistent journal identity"));
                }
                tx.execute_batch(
                    "ALTER TABLE codel_dispatch RENAME COLUMN id TO request_id;
                     UPDATE codel_dispatch SET data=json_set(json_remove(data,'$.id'),'$.request_id',request_id);",
                ).map_err(unavailable)?;
                tx.commit().map_err(unavailable)?;
            }
            db.execute_batch(
                "CREATE INDEX IF NOT EXISTS codel_dispatch_execution
                ON codel_dispatch(json_extract(data,'$.execution_id'))",
            )
            .map_err(unavailable)?;
            db
        } else {
            let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(unavailable)?;
            db.busy_timeout(Duration::from_millis(5000))
                .map_err(unavailable)?;
            db
        };
        Ok(Self { db, _lock: lock })
    }
    pub fn insert_new(&self, entry: &Entry) -> Result<()> {
        let data = serde_json::to_string(entry).map_err(unavailable)?;
        let changed = self
            .db
            .execute(
                "INSERT INTO codel_dispatch VALUES (?1,?2,?3)",
                params![
                    entry.key()?,
                    !entry.done() && entry.phase != Phase::Rejected,
                    data
                ],
            )
            .map_err(unavailable)?;
        if changed != 1 {
            return Err(unavailable("journal row already exists"));
        }
        Ok(())
    }
    pub fn save_expected(&self, entry: &Entry, expected: Phase) -> Result<()> {
        let data = serde_json::to_string(entry).map_err(unavailable)?;
        let expected = serde_json::to_value(expected).map_err(unavailable)?;
        let expected = expected.as_str().ok_or_else(invalid)?;
        let changed = self
            .db
            .execute(
                "UPDATE codel_dispatch SET pending=?2, data=?3
                 WHERE request_id=?1 AND json_extract(data,'$.phase')=?4",
                params![
                    entry.key()?,
                    !entry.done() && entry.phase != Phase::Rejected,
                    data,
                    expected
                ],
            )
            .map_err(unavailable)?;
        if changed != 1 {
            return Err(unavailable("journal phase changed concurrently"));
        }
        Ok(())
    }
    pub fn contains_execution(&self, execution_id: &str) -> Result<bool> {
        self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM codel_dispatch WHERE json_extract(data,'$.execution_id')=?)",
            [execution_id], |row| row.get(0),
        ).map_err(unavailable)
    }
    pub fn get(&self, key: &str) -> Result<Option<Entry>> {
        let raw: Option<String> = self
            .db
            .query_row(
                "SELECT data FROM codel_dispatch WHERE request_id=?",
                [key],
                |r| r.get(0),
            )
            .optional()
            .map_err(unavailable)?;
        raw.map(|s| {
            let entry: Entry = serde_json::from_str(&s).map_err(unavailable)?;
            if entry.key()? != key {
                return Err(unavailable("inconsistent journal identity"));
            }
            Ok(entry)
        })
        .transpose()
    }
    pub fn pending(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .db
            .prepare("SELECT request_id FROM codel_dispatch WHERE pending=1 ORDER BY request_id")
            .map_err(unavailable)?;
        let rows = stmt.query_map([], |r| r.get(0)).map_err(unavailable)?;
        rows.collect::<rusqlite::Result<_>>().map_err(unavailable)
    }
}
