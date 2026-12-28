//! Private, single-writer result database. Never publish the input spool.
use super::{file_hash, output_error, Context};
use codel::{backtest::RunSummary, err, Result, Value};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::json;
use std::{collections::HashMap, fs::File, path::Path};

pub(super) const NAME: &str = "results.sqlite";
pub(super) const VERSION: u64 = 1;

// Bound the dictionary even when each decision contains a distinct identifier.
// Keys are exact serialized values. Eviction can only change storage size.
#[derive(Default)]
struct Dictionary {
    keys: HashMap<String, i64>,
    bytes: usize,
}

impl Dictionary {
    fn intern(&mut self, db: &Connection, v: &Value) -> rusqlite::Result<i64> {
        let body = v.to_string();
        if let Some(id) = self.keys.get(&body) {
            return Ok(*id);
        }
        let id = db
            .prepare_cached("INSERT INTO payloads(body) VALUES (?)")?
            .insert([&body])?;
        if body.len() <= 64 * 1024 {
            if self.keys.len() >= 8192 || self.bytes + body.len() > 4 * 1024 * 1024 {
                self.keys.clear();
                self.bytes = 0;
            }
            self.bytes += body.len();
            self.keys.insert(body, id);
        }
        Ok(id)
    }
}

pub(super) struct Writer {
    db: Connection,
    dict: Dictionary,
}

impl Writer {
    pub fn new(root: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(root.join(NAME))?;
        // A single transaction in a fresh staging directory. Closing early
        // rolls it back. Nothing outside staging ever sees an incomplete run.
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=DELETE; BEGIN IMMEDIATE;")?;
        db.execute_batch(include_str!("results.sql"))?;
        Ok(Self {
            db,
            dict: Dictionary::default(),
        })
    }

    pub fn append(&mut self, index: usize, mut row: Value) -> rusqlite::Result<()> {
        let db = &self.db;
        let outcome = |name: &str| row[name]["decision"]["outcome"].as_str();
        db.prepare_cached("INSERT INTO samples VALUES (?,?,?,?,?,?,?,?)")?
            .execute(params![
                index,
                row["id"].as_str(),
                row["as_of"].as_i64(),
                row["status"].as_str(),
                outcome("baseline"),
                outcome("candidate"),
                row["diff"]["changed"].as_bool(),
                row["diff"]["outcome_changed"].as_bool()
            ])?;
        for side in ["baseline", "candidate"] {
            let Some(value) = row.get_mut(side) else {
                continue;
            };
            let fields = value.as_object_mut().ok_or(rusqlite::Error::InvalidQuery)?;
            let mut take = |key: &str| {
                fields
                    .remove(key)
                    .map(|v| self.dict.intern(db, &v))
                    .transpose()
            };
            let path = take("path")?;
            let hits = take("hits")?;
            let decision = take("decision")?;
            let detail = self.dict.intern(db, value)?;
            db.prepare_cached("INSERT INTO side_results VALUES (?,?,?,?,?,?,?,?)")?
                .execute(params![
                    index,
                    side,
                    value["status"].as_str(),
                    value["code"].as_str(),
                    detail,
                    path,
                    hits,
                    decision
                ])?;
        }
        if let Some(diff) = row.get("diff") {
            let id = self.dict.intern(db, diff)?;
            db.prepare_cached("INSERT INTO diffs VALUES (?,?)")?
                .execute((index, id))?;
        }
        Ok(())
    }

    pub fn diagnostic(&self, index: usize, side: &str, error: &Value) -> rusqlite::Result<()> {
        self.db
            .prepare_cached("INSERT INTO errors VALUES (?,?,?)")?
            .execute((index, side, error.to_string()))?;
        Ok(())
    }

    pub fn finish(
        self,
        ctx: &Context,
        root: &Path,
        reports: &RunSummary,
        count: usize,
        paired: bool,
    ) -> Result<Value> {
        let db = self.db;
        db.execute(
            "INSERT INTO run_reports VALUES (1,?,?,?)",
            (
                reports.summary.to_string(),
                reports.transitions.to_string(),
                reports.coverage.to_string(),
            ),
        )
        .map_err(output_error)?;
        db.execute_batch(
            "CREATE INDEX changed_samples ON samples(sample_index) WHERE changed=1;
            CREATE INDEX outcome_changed_samples ON samples(sample_index) WHERE outcome_changed=1;
            CREATE INDEX side_errors ON side_results(side,code,sample_index) WHERE code IS NOT NULL;
            COMMIT;",
        )
        .map_err(output_error)?;
        ctx.check("publish")?;
        let counts = counts(&db).map_err(output_error)?;
        let comparable = reports.summary["comparable"].as_u64().unwrap_or_default();
        if counts
            != (
                count as u64,
                count as u64 * if paired { 2 } else { 1 },
                comparable,
            )
            || !healthy(&db).map_err(output_error)?
        {
            return Err(output_error(()));
        }
        db.close().map_err(output_error)?;
        let path = root.join(NAME);
        File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.sync_all())
            .map_err(output_error)?;
        let digest = file_hash(&path).map_err(output_error)?;
        Ok(json!({(NAME):digest}))
    }
}

fn counts(db: &Connection) -> rusqlite::Result<(u64, u64, u64)> {
    db.query_row(
        "SELECT (SELECT count(*) FROM samples),
                (SELECT count(*) FROM side_results),
                (SELECT count(*) FROM diffs)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
}

fn healthy(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
        .map(|v| v == "ok")
}

// Keep one read snapshot open for all checks, including per-row replay.
pub(super) struct Reader(Connection);

impl Reader {
    pub fn open(root: &Path, m: &Value) -> Result<Self> {
        let invalid = || err("E_DATASET", "invalid SQLite baseline").stage("validate");
        let path = root.join(NAME);
        if m["sqlite_schema_version"] != VERSION
            || m["decisions_sha256"].as_str().is_none_or(|s| s.len() != 64)
            || m["files"][NAME] != file_hash(&path).map_err(|_| invalid())?
            || ["-journal", "-wal", "-shm"]
                .iter()
                .any(|s| root.join(format!("{NAME}{s}")).exists())
        {
            return Err(invalid());
        }
        let count = m["row_count"].as_u64().ok_or_else(invalid)?;
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| invalid())?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN;")
            .map_err(|_| invalid())?;
        if db
            .query_row("PRAGMA user_version", [], |r| r.get::<_, u64>(0))
            .map_err(|_| invalid())?
            != VERSION
            || !healthy(&db).map_err(|_| invalid())?
            || counts(&db).map_err(|_| invalid())? != (count, count, 0)
        {
            return Err(invalid());
        }
        Ok(Self(db))
    }

    pub fn row(&self, index: usize) -> Result<Value> {
        let invalid = || err("E_REPLAY", "invalid saved SQLite row").stage("replay");
        let mut stmt = self
            .0
            .prepare_cached(
                "SELECT s.id, s.as_of, s.status, s.candidate_outcome, c.code, c.side_json
             FROM samples s JOIN sides c USING(sample_index)
             WHERE s.sample_index=? AND c.side='candidate' AND c.status=s.status
               AND s.baseline_outcome IS NULL AND s.changed IS NULL AND s.outcome_changed IS NULL",
            )
            .map_err(|_| invalid())?;
        let mut rows = stmt.query([index]).map_err(|_| invalid())?;
        let r = rows.next().map_err(|_| invalid())?.ok_or_else(invalid)?;
        let id: String = r.get(0).map_err(|_| invalid())?;
        let as_of: i64 = r.get(1).map_err(|_| invalid())?;
        let status: String = r.get(2).map_err(|_| invalid())?;
        let outcome: Option<String> = r.get(3).map_err(|_| invalid())?;
        let code: Option<String> = r.get(4).map_err(|_| invalid())?;
        let body: String = r.get(5).map_err(|_| invalid())?;
        let side: Value = codel::strict_json(body.as_bytes()).map_err(|_| invalid())?;
        if side["status"] != status
            || side["decision"]["outcome"].as_str() != outcome.as_deref()
            || side["code"].as_str() != code.as_deref()
        {
            return Err(invalid());
        }
        Ok(json!({
            "schema_version":super::SCHEMA_VERSION, "index":index, "id":id,
            "as_of":as_of, "status":status, "candidate":side
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicting_payloads_does_not_invalidate_prior_ids() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("results.sql")).unwrap();
        let mut dict = Dictionary::default();
        let first = dict.intern(&db, &json!({"v":0})).unwrap();
        for i in 1..=8192 {
            dict.intern(&db, &json!({"v":i})).unwrap();
        }
        let second = dict.intern(&db, &json!({"v":0})).unwrap();
        assert_ne!(first, second);
        assert_eq!(dict.intern(&db, &json!({"v":0})).unwrap(), second);
        for id in [first, second] {
            let body: String = db
                .query_row("SELECT body FROM payloads WHERE payload_id=?", [id], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(body, json!({"v":0}).to_string());
        }
    }
}
