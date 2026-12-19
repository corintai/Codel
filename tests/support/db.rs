use codel::{err, Call, Provider, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::sync::Mutex;

pub struct Db(Mutex<Connection>);

fn read_state(db: &Connection, binding: &str, id: &str, key: &Value) -> Value {
    db.query_row(
        "SELECT value,revision FROM states WHERE provider=? AND resource=? AND typed_key=?",
        params![binding, id, key.to_string()],
        |row| {
            let value: Value = serde_json::from_str(&row.get::<_, String>(0)?).unwrap();
            Ok(json!({"found":true,"value":value,"revision":row.get::<_,i64>(1)?}))
        },
    )
    .optional()
    .unwrap()
    .unwrap_or_else(|| json!({"found":false}))
}

fn store(id: &str) -> &str {
    if id == "strikes" {
        "moderation_store"
    } else {
        "case_store"
    }
}
impl Db {
    pub fn new() -> Self {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../data/fixtures.sql"))
            .unwrap();
        Self(Mutex::new(db))
    }
    pub fn sql(&self, sql: &str) {
        self.0.lock().unwrap().execute_batch(sql).unwrap()
    }
    pub fn state(&self, binding: &str, id: &str, key: &Value) -> Value {
        read_state(&self.0.lock().unwrap(), binding, id, key)
    }
    fn commit(&self, c: &Call) -> Result<Value> {
        let mut db = self.0.lock().unwrap();
        let tx = db.transaction().unwrap();
        // Check each revision just before writing. Dropping the transaction
        // on a stale later row must roll back the earlier rows too.
        for write in c.args.as_array().unwrap() {
            let id = write["id"].as_str().unwrap();
            let key = &write["key"];
            let old = read_state(&tx, store(id), id, key);
            if old != write["baseline"] {
                return Err(err("E_STATE_CONFLICT", "stale state baseline"));
            }
            tx.execute(
                "INSERT INTO states VALUES (?1,?2,?3,?4,1)
                        ON CONFLICT(provider,resource,typed_key) DO UPDATE
                        SET value=excluded.value,revision=states.revision+1",
                params![store(id), id, key.to_string(), write["value"].to_string()],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        Ok(json!({"committed":true}))
    }
}
impl Provider for Db {
    fn call(&self, c: &Call) -> Result<Value> {
        if c.kind == "commit" {
            return self.commit(c);
        }
        let db = self.0.lock().unwrap();
        match (c.kind.as_str(), c.binding.as_str(), c.id.as_str()) {
            ("state", _, id) => Ok(read_state(&db, store(id), id, &c.args)),
            ("feature", _, "payment_count_1h" | "payment_amount_1h") => {
                assert_eq!(c.args["window_seconds"], 3600);
                let mut stmt = db
                    .prepare(
                        "SELECT customer_id,occurred_at,status,currency,amount_cents
                     FROM payments WHERE visible_at <= ? ORDER BY rowid",
                    )
                    .unwrap();
                let rows = stmt
                    .query_map([c.as_of], |r| {
                        Ok(json!({
                            "customer_id":r.get::<_,String>(0)?,"occurred_at":r.get::<_,String>(1)?,
                            "status":r.get::<_,String>(2)?,"currency":r.get::<_,String>(3)?,
                            "amount_cents":r.get::<_,i64>(4)?
                        }))
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap();
                Ok(json!({"timestamp":"occurred_at","rows":rows}))
            }
            ("feature", _, "account_age_days") => {
                let mut stmt = db
                    .prepare("SELECT customer_id,created_at FROM profiles ORDER BY customer_id")
                    .unwrap();
                let rows = stmt
                    .query_map([], |r| {
                        Ok(json!({
                            "customer_id":r.get::<_,String>(0)?,
                            "created_at":r.get::<_,String>(1)?
                        }))
                    })
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap();
                Ok(json!({"timestamp":"created_at","rows":rows}))
            }
            ("lookup", _, "customer_trust_score") => {
                let score = db
                    .query_row(
                        "SELECT trust FROM profiles WHERE customer_id=?",
                        [c.args["key"]["customer_id"].as_str().unwrap()],
                        |r| r.get::<_, Option<i64>>(0),
                    )
                    .optional()
                    .unwrap();
                Ok(match score {
                    Some(n) => json!({"found":true,"value":n}),
                    None => json!({"found":false}),
                })
            }
            ("list", binding, "trusted_customers" | "blocked_emails") if binding == c.id => {
                let found: bool = db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM members WHERE list_id=? AND item=?)",
                        params![binding, c.args.as_str().unwrap()],
                        |r| r.get(0),
                    )
                    .unwrap();
                Ok(json!(found))
            }
            _ => panic!("unexpected provider call {c:?}"),
        }
    }
}
