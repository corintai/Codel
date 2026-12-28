use super::Context;
use codel::{
    backtest::{EventPlan, EventRow, InitialState, Source, Supplement},
    err, Policy, Record, ResourceCatalog, Result, Value,
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Write},
    path::Path,
};

pub(super) fn catalog(path: &Path) -> Result<ResourceCatalog> {
    let bytes = std::fs::read(path)
        .map_err(|_| err("E_BINDING", "unreadable Catalog").stage("validate"))?;
    ResourceCatalog::from_json(&bytes)
}

pub(super) fn snapshot(path: &Path, archive: Option<&Path>) -> Result<(InitialState, Value)> {
    if path == Path::new("empty") {
        return Ok((InitialState::empty(), json!({"kind":"empty"})));
    }
    let invalid = || {
        err("E_DATASET", "invalid initial State snapshot")
            .stage("validate")
            .at(&path.to_string_lossy(), "")
    };
    let bytes = std::fs::read(path).map_err(|_| invalid())?;
    let snapshot = InitialState::from_json(&bytes).map_err(|_| invalid())?;
    if let Some(dir) = archive {
        let mut file = File::create_new(dir.join("initial.json")).map_err(super::output_error)?;
        file.write_all(&bytes).map_err(super::output_error)?;
        file.sync_all().map_err(super::output_error)?;
    }
    Ok((
        snapshot,
        json!({"kind":"snapshot","sha256":format!("{:x}",Sha256::digest(&bytes))}),
    ))
}

/// Hash exactly the bytes supplied to the compiler. No second filesystem
/// traversal or discovery of bindings, even for provider-bound actions.
pub(super) fn compile(
    root: &Path,
    entry: Option<&str>,
    input: &str,
    catalog: Option<&ResourceCatalog>,
    archive: Option<&Path>,
) -> Result<(Policy, Value)> {
    let entry = match entry {
        Some(e) => e,
        None => Policy::repository_entry(root)?,
    };
    let schema = codel::read_source(root, input)?;
    let sources = RefCell::new(BTreeMap::new());
    let compiled = compile_sources(entry, input, &schema, catalog, |path| {
        let source = codel::read_source(root, path)?;
        if archive.is_some() {
            sources.borrow_mut().insert(path.to_owned(), source.clone());
        }
        Ok(source)
    })?;
    if let Some(dir) = archive {
        let saved = super::saved::Sources {
            entry: entry.to_owned(),
            input: input.to_owned(),
            schema,
            files: sources.into_inner(),
            catalog: catalog.cloned(),
        };
        super::write_json(&dir.join("policy.json"), &saved).map_err(super::output_error)?;
    }
    Ok(compiled)
}

pub(super) fn compile_sources(
    entry: &str,
    input: &str,
    schema: &str,
    catalog: Option<&ResourceCatalog>,
    read: impl Fn(&str) -> Result<String>,
) -> Result<(Policy, Value)> {
    let files = RefCell::new(BTreeMap::new());
    let language = RefCell::new(Value::Null);
    let policy = Policy::compile(&[entry], schema, |path| {
        let source = read(path)?;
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
    let mut identity = json!({"revision":policy.revision(),"entry":entry,"language_version":language.into_inner(),
        "sources":files.into_inner(),"input":input,"input_sha256":format!("{:x}",Sha256::digest(schema))});
    if let Some(catalog) = catalog {
        identity["catalog_revision"] = json!(catalog.revision());
        return Ok((policy.with_catalog(catalog)?, identity));
    }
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
    pub csv: bool,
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
        codel_lang::check_unique_json(&buf).map_err(|_| bad())?;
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

// A valid Event may contain a number beyond the JSON Value range.
// Preserve the original bytes for per-policy checks. Only facts may defer
// numeric decoding. The envelope and all observations remain strict.
pub(super) fn row_value(bytes: &[u8]) -> Result<Value> {
    use serde_json::value::RawValue;
    if let Ok(value) = serde_json::from_slice(bytes) {
        return Ok(value);
    }
    let bad = |_| err("E_DATASET", "invalid event").stage("validate");
    let mut envelope: BTreeMap<String, &RawValue> = serde_json::from_slice(bytes).map_err(bad)?;
    let invalid = || err("E_DATASET", "invalid event").stage("validate");
    let facts = envelope.remove("facts").ok_or_else(invalid)?;
    let mut row = serde_json::from_slice::<Value>(&serde_json::to_vec(&envelope).map_err(bad)?)
        .map_err(bad)?;
    if row["kind"] != "event" {
        return Err(invalid());
    }
    let fields: BTreeMap<String, &RawValue> = serde_json::from_str(facts.get()).map_err(bad)?;
    row["facts"] = Value::Object(
        fields
            .into_iter()
            .map(|(key, v)| Ok((key, codel_lang::request::event_value(v)?)))
            .collect::<serde_json::Result<_>>()
            .map_err(bad)?,
    );
    Ok(row)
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
    archive: Option<&Path>,
) -> Result<Dataset> {
    let mut db = Connection::open(spool).map_err(spool_error)?;
    let tx = db.transaction().map_err(spool_error)?;
    tx.execute_batch("CREATE TABLE rows(id TEXT UNIQUE NOT NULL, line BLOB NOT NULL, as_of INTEGER NOT NULL, extra BLOB)")
        .map_err(spool_error)?;
    let invalid = || err("E_DATASET", "invalid row").stage("validate");
    let mut events = None;
    let mut event_mock = false;
    let mut previous = None;
    let csv = options
        .dataset
        .as_deref()
        .is_some_and(super::wide::detected);
    let (count, digest) = {
        let mut insert = tx
            .prepare("INSERT INTO rows(id,line,as_of,extra) VALUES (?, ?, ?, ?) ON CONFLICT(id) DO NOTHING")
            .map_err(spool_error)?;
        let path = options
            .dataset
            .as_deref()
            .ok_or_else(|| err("E_USAGE", "missing dataset").stage("arguments"))?;
        let mut accept = |buf: &[u8], replies: Option<&[u8]>| {
            let raw = row_value(buf)?;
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
                options.save_baseline
                    || options.baseline_run.is_some()
                    || options.initial_state.is_some()
                    || plan.baseline.is_none()
                    || options.project_facts
                    || (options.supplement.is_none()
                        && (options.allow_mock || options.workers.is_some()))
            };
            if illegal {
                return Err(
                    err("E_USAGE", "invalid backtest arguments for dataset").stage("arguments")
                );
            }
            // Candidate and Event input failures belong to the affected
            // side. Only malformed baseline Records invalidate the dataset.
            let (id, as_of) = if is_event {
                let row = decode_event(raw)?;
                if options.initial_state.is_some() {
                    row.validate_continuous(plan, previous)?;
                    previous = Some(row.as_of);
                } else {
                    row.validate(plan)?;
                }
                event_mock |= row.observations.iter().any(|o| o.source == Source::Mock);
                (row.id, row.as_of)
            } else {
                let row: Envelope = serde_json::from_value(raw).map_err(|_| invalid())?;
                if let Some(baseline) = plan.baseline {
                    baseline.check_record_numbers(buf, &["record", "facts"], &row.record)?;
                }
                if row.schema_version != super::SCHEMA_VERSION
                    || row.kind != "record"
                    || row.id.trim().is_empty()
                {
                    return Err(invalid());
                }
                (row.id, row.record.as_of)
            };
            if insert
                .execute((&id, buf, as_of, replies))
                .map_err(spool_error)?
                != 1
            {
                return Err(invalid());
            }
            Ok(())
        };
        if csv {
            super::wide::scan(ctx, path, archive, plan, accept)?
        } else {
            scan(ctx, path, 0, |buf| accept(buf, None))?
        }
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
                item.validate_for_plan(
                    codel::backtest::Plan {
                        baseline: plan.baseline.ok_or_else(invalid)?,
                        candidate: plan.candidate,
                    },
                    as_of,
                    options.allow_mock,
                )?;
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
        csv,
        event_mock,
        db,
        count,
        digest,
        extra,
    })
}
