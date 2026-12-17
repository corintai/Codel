use super::Context;
use codel::{
    backtest::{EventPlan, EventRow, Source, Supplement},
    err, Policy, Record, Result, Value,
};
use rusqlite::Connection;
use serde::{de, Deserialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

/// Hash exactly the bytes supplied to the compiler. No second filesystem
/// traversal or discovery of bindings, even for provider-bound actions.
pub(super) fn compile(root: &Path, entry: Option<&str>, input: &str) -> Result<(Policy, Value)> {
    let entry = match entry {
        Some(e) => e,
        None => Policy::repository_entry(root)?,
    };
    let schema = codel::read_source(root, input)?;
    let files = RefCell::new(BTreeMap::new());
    let language = RefCell::new(Value::Null);
    let policy = Policy::compile(&[entry], &schema, |path| {
        let source = codel::read_source(root, path)?;
        if path == entry {
            for doc in codel::decode_source(&source)? {
                if let Some(version) = doc.get("codel") {
                    language.replace(version.clone());
                }
            }
        }
        files
            .borrow_mut()
            .insert(path.to_owned(), format!("{:x}", Sha256::digest(&source)));
        Ok(source)
    })?;
    let identity = json!({"revision":policy.revision(),"entry":entry,"language_version":language.into_inner(),
        "sources":files.into_inner(),"input":input,"input_sha256":format!("{:x}",Sha256::digest(schema))});
    Ok((policy, identity))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Envelope {
    schema_version: u32,
    kind: String,
    pub id: String,
    pub record: Record,
}

// serde_json::Value normally accepts duplicate object keys, including inside
// arbitrary facts, call arguments and decision outputs. Check before decoding.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(Unique)
    }
}
impl<'de> de::Visitor<'de> for Unique {
    type Value = Self;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON with unique keys")
    }
    fn visit_unit<E>(self) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_bool<E>(self, _: bool) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> std::result::Result<Self, E> {
        Ok(self)
    }
    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Self, A::Error> {
        while seq.next_element::<Unique>()?.is_some() {}
        Ok(self)
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self, A::Error> {
        let mut keys = std::collections::BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate key"));
            }
            map.next_value::<Unique>()?;
        }
        Ok(self)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExtraEnvelope {
    schema_version: u32,
    kind: String,
    id: String,
    pub observations: Vec<Supplement>,
}

pub(super) struct ExtraInfo {
    pub digest: String,
    pub rows: usize,
    pub observations: usize,
    pub has_mock: bool,
}

pub(super) struct Dataset {
    pub events: bool,
    pub event_mock: bool,
    pub db: Connection,
    pub count: usize,
    pub digest: String,
    pub extra: Option<ExtraInfo>,
}

fn spool_error(_: rusqlite::Error) -> codel::Error {
    err("E_OUTPUT", "cannot freeze dataset").stage("validate")
}

fn scan(
    ctx: &Context,
    path: &Path,
    offset: usize,
    mut visit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<(usize, String)> {
    let invalid = |line: usize| {
        err("E_DATASET", "invalid backtest input")
            .stage("validate")
            .at(&path.to_string_lossy(), &line.to_string())
    };
    let mut reader = BufReader::new(File::open(path).map_err(|_| invalid(0))?);
    let mut hash = Sha256::new();
    let mut buf = Vec::new();
    let mut count = 0;
    loop {
        ctx.check("validate")?;
        buf.clear();
        let bad = || invalid(count + 1);
        if reader.read_until(b'\n', &mut buf).map_err(|_| bad())? == 0 {
            break;
        }
        hash.update(&buf);
        serde_json::from_slice::<Unique>(&buf).map_err(|_| bad())?;
        visit(&buf).map_err(|e| if e.code == "E_DATASET" { bad() } else { e })?;
        count += 1;
        if count % 1024 == 0 {
            ctx.progress("validate", offset + count, None);
        }
    }
    if count == 0 {
        return Err(invalid(1));
    }
    Ok((count, format!("{:x}", hash.finalize())))
}

// The scanner has already rejected duplicate keys. Use a closed envelope
// and keep the SDK EventRow independent of the file protocol.
pub(super) fn decode_event(mut value: Value) -> Result<EventRow> {
    let invalid = || err("E_DATASET", "invalid event").stage("validate");
    let map = value.as_object_mut().ok_or_else(invalid)?;
    if map.remove("kind").as_ref().and_then(Value::as_str) != Some("event")
        || map
            .remove("schema_version")
            .as_ref()
            .and_then(Value::as_u64)
            != Some(super::SCHEMA_VERSION.into())
    {
        return Err(invalid());
    }
    for entry in value["observations"].as_array().ok_or_else(invalid)? {
        let obs = &entry["observation"];
        if obs.as_object().map(|o| o.len()) != Some(2)
            || obs["call"].as_object().map(|o| o.len()) != Some(6)
            || entry.get("available_at").is_some_and(Value::is_null)
        {
            return Err(invalid());
        }
    }
    serde_json::from_value(value).map_err(|_| invalid())
}

pub(super) fn validate(
    ctx: &Context,
    options: &super::Options,
    plan: &EventPlan<'_>,
    spool: &Path,
) -> Result<Dataset> {
    let mut db = Connection::open(spool).map_err(spool_error)?;
    let tx = db.transaction().map_err(spool_error)?;
    tx.execute_batch("CREATE TABLE rows(id TEXT UNIQUE NOT NULL, line BLOB NOT NULL, as_of INTEGER NOT NULL, extra BLOB)")
        .map_err(spool_error)?;
    let invalid = || err("E_DATASET", "invalid row").stage("validate");
    let mut events = None;
    let mut event_mock = false;
    let (count, digest) = {
        let mut insert = tx
            .prepare("INSERT INTO rows(id,line,as_of) VALUES (?, ?, ?) ON CONFLICT(id) DO NOTHING")
            .map_err(spool_error)?;
        scan(ctx, &options.dataset, 0, |buf| {
            let raw: Value = serde_json::from_slice(buf).map_err(|_| invalid())?;
            let is_event = match raw["kind"].as_str() {
                Some("event") => true,
                Some("record") => false,
                _ => return Err(invalid()),
            };
            if *events.get_or_insert(is_event) != is_event {
                return Err(invalid());
            }
            let illegal = if is_event {
                options.supplement.is_some()
            } else {
                plan.baseline.is_none()
                    || options.project_facts
                    || (options.supplement.is_none()
                        && (options.allow_mock || options.workers.is_some()))
            };
            if illegal {
                return Err(
                    err("E_USAGE", "invalid backtest arguments for dataset").stage("arguments")
                );
            }
            let (id, as_of) = if is_event {
                let row = decode_event(raw)?;
                row.validate(plan)?;
                event_mock |= row.observations.iter().any(|o| o.source == Source::Mock);
                (row.id, row.as_of)
            } else {
                let row: Envelope = serde_json::from_value(raw).map_err(|_| invalid())?;
                if row.schema_version != super::SCHEMA_VERSION
                    || row.kind != "record"
                    || row.id.trim().is_empty()
                {
                    return Err(invalid());
                }
                (row.id, row.record.as_of)
            };
            if insert.execute((&id, buf, as_of)).map_err(spool_error)? != 1 {
                return Err(invalid());
            }
            Ok(())
        })?
    };
    let extra = if let Some(path) = &options.supplement {
        // UPDATE only a known, previously unmatched ID. Preserve original rowid.
        let mut attach = tx
            .prepare("UPDATE rows SET extra=? WHERE id=? AND extra IS NULL RETURNING as_of")
            .map_err(spool_error)?;
        let mut observations = 0;
        let mut has_mock = false;
        let (rows, digest) = scan(ctx, path, count, |buf| {
            // Record decoding stays forward compatible. Supplement v1 is
            // closed, including the embedded Observation and Call objects.
            let raw: Value = serde_json::from_slice(buf).map_err(|_| invalid())?;
            for entry in raw["observations"].as_array().ok_or_else(invalid)? {
                let obs = &entry["observation"];
                if obs.as_object().map(|o| o.len()) != Some(2)
                    || obs["call"].as_object().map(|o| o.len()) != Some(6)
                {
                    return Err(invalid());
                }
            }
            let row: ExtraEnvelope = serde_json::from_value(raw).map_err(|_| invalid())?;
            if row.schema_version != super::SCHEMA_VERSION || row.kind != "supplement" {
                return Err(invalid());
            }
            let as_of = attach
                .query_row((buf, &row.id), |r| r.get::<_, i64>(0))
                .map_err(|e| {
                    if matches!(e, rusqlite::Error::QueryReturnedNoRows) {
                        invalid()
                    } else {
                        spool_error(e)
                    }
                })?;
            for item in &row.observations {
                item.validate(plan.candidate, as_of, options.allow_mock)?;
                has_mock |= item.source == Source::Mock;
            }
            observations += row.observations.len();
            Ok(())
        })?;
        Some(ExtraInfo {
            rows,
            digest,
            observations,
            has_mock,
        })
    } else {
        None
    };
    tx.commit().map_err(spool_error)?;
    db.execute_batch("PRAGMA query_only=ON")
        .map_err(spool_error)?;
    let validated = count + extra.as_ref().map_or(0, |info| info.rows);
    ctx.progress("validate", validated, Some(validated));
    Ok(Dataset {
        events: events.unwrap_or_default(),
        event_mock,
        db,
        count,
        digest,
        extra,
    })
}
