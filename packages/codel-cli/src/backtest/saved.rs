//! A reusable single-policy Event run. Never resolve paths supplied by the
//! manifest on disk. The original policy compiles only from its saved map.
use super::{file_hash, input, output, sqlite, Options, REPORTS};
use codel::{
    backtest::{EventPlan, EventResult, SCHEMA_VERSION},
    err, Error, Policy, ResourceCatalog, Result, Value,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::Path,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sources {
    pub entry: String,
    pub input: String,
    pub schema: String,
    pub files: BTreeMap<String, String>,
    pub catalog: Option<ResourceCatalog>,
}

enum Decisions {
    Lines {
        reader: BufReader<File>,
        raw: Sha256,
        line: Vec<u8>,
    },
    Sqlite(sqlite::Reader),
}

pub(super) struct Run {
    pub sources: Sources,
    manifest: Value,
    manifest_sha256: String,
    decisions: Decisions,
    digest: Sha256,
}

fn invalid() -> Error {
    err("E_DATASET", "invalid saved baseline").stage("validate")
}

impl Run {
    pub fn load(root: &Path, options: &mut Options, cancelled: &dyn Fn() -> bool) -> Result<Self> {
        let read = |name: &str| fs::read(root.join(name)).map_err(|_| invalid());
        let bytes = read("manifest.json")?;
        let manifest: Value = codel::strict_json(&bytes).map_err(|_| invalid())?;
        let m = &manifest;
        if m["schema_version"] != SCHEMA_VERSION
            || m["saved_baseline"]["schema_version"] != 1
            || m["status"] != "completed"
            || m["dataset_kind"] != "event"
            || m.get("baseline").is_some()
            || m["run_id"].as_str().is_none_or(str::is_empty)
        {
            return Err(invalid());
        }
        options.project_facts = match m["input_mode"].as_str() {
            Some("strict") => false,
            Some("project") => true,
            _ => return Err(invalid()),
        };
        let dir = root.join("inputs");
        options.dataset = Some(dir.join("events.jsonl"));
        options.initial_state = match (m["mode"].as_str(), m["initial_state"]["kind"].as_str()) {
            (Some("independent"), None) if m.get("initial_state").is_none() => None,
            (Some("continuous"), Some("empty")) => Some("empty".into()),
            (Some("continuous"), Some("snapshot")) => Some(dir.join("initial.json")),
            _ => return Err(invalid()),
        };
        options.mode = m["mode"].as_str().unwrap().to_owned();
        let policy = read("inputs/policy.json")?;
        if m["saved_baseline"]["policy_sha256"] != format!("{:x}", Sha256::digest(&policy)) {
            return Err(invalid());
        }
        let sources = codel::strict_json(&policy).map_err(|_| invalid())?;
        // v1 archives written before SQLite did not specify a format.
        let format = match m.get("output_format") {
            None => "jsonl",
            Some(v) => v.as_str().ok_or_else(invalid)?,
        };
        if cancelled() {
            return Err(err("E_CANCELLED", "cancelled").stage("validate"));
        }
        let decisions = match format {
            "sqlite" => Decisions::Sqlite(sqlite::Reader::open(root, m)?),
            "jsonl" => {
                for name in REPORTS {
                    if cancelled() {
                        return Err(err("E_CANCELLED", "cancelled").stage("validate"));
                    }
                    // Reject damaged archives before evaluation. Recheck the exact
                    // decision bytes consumed during replay in case they change.
                    if m["files"][name] != file_hash(&root.join(name)).map_err(|_| invalid())? {
                        return Err(invalid());
                    }
                }
                Decisions::Lines {
                    reader: BufReader::new(
                        File::open(root.join("decisions.jsonl")).map_err(|_| invalid())?,
                    ),
                    raw: Sha256::new(),
                    line: Vec::new(),
                }
            }
            _ => return Err(invalid()),
        };
        Ok(Self {
            sources,
            manifest,
            manifest_sha256: format!("{:x}", Sha256::digest(bytes)),
            decisions,
            digest: Sha256::new(),
        })
    }

    pub fn compile(&self) -> Result<(Policy, Value)> {
        let s = &self.sources;
        let compiled =
            input::compile_sources(&s.entry, &s.input, &s.schema, s.catalog.as_ref(), |path| {
                s.files.get(path).cloned().ok_or_else(invalid)
            })?;
        if compiled.1 != self.manifest["candidate"] {
            return Err(invalid());
        }
        Ok(compiled)
    }

    pub fn verify_inputs(
        &self,
        data: &input::Dataset,
        plan: &EventPlan<'_>,
        initial: Option<&Value>,
    ) -> Result<()> {
        let m = &self.manifest;
        let tier = if data.event_mock {
            "synthetic_mixed"
        } else if initial.is_some() {
            "continuous_scenario"
        } else {
            "historical_event"
        };
        if m["dataset_sha256"] != data.digest
            || m["row_count"] != data.count
            || m["limits"] != json!(plan.limits)
            || m.get("initial_state") != initial
            || m["evidence_tier"] != tier
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn verify_row(&mut self, row: &EventResult) -> Result<()> {
        let mismatch = || err("E_REPLAY", "saved baseline result differs").stage("replay");
        let mut old: Value = match &mut self.decisions {
            Decisions::Lines { reader, raw, line } => {
                line.clear();
                reader.read_until(b'\n', line).map_err(|_| mismatch())?;
                raw.update(&*line);
                codel::strict_json(line).map_err(|_| mismatch())?
            }
            Decisions::Sqlite(db) => db.row(row.index)?,
        };
        output::hash_row(&mut self.digest, &mut old).map_err(|_| mismatch())?;
        let base = row.baseline.as_ref().ok_or_else(mismatch)?;
        if old["schema_version"] != SCHEMA_VERSION
            || old["index"] != row.index
            || old["id"] != row.id
            || old["as_of"] != row.as_of
            || old["status"] != json!(base.result.status)
            || old["candidate"] != json!(base)
        {
            return Err(mismatch());
        }
        Ok(())
    }

    pub fn finish(self) -> Result<Value> {
        if let Decisions::Lines {
            mut reader, raw, ..
        } = self.decisions
        {
            if !reader.fill_buf().map_err(|_| invalid())?.is_empty()
                || self.manifest["files"]["decisions.jsonl"] != format!("{:x}", raw.finalize())
            {
                return Err(invalid());
            }
        }
        if (self.manifest["output_format"] == "sqlite"
            || self.manifest.get("decisions_sha256").is_some())
            && self.manifest["decisions_sha256"] != format!("{:x}", self.digest.finalize())
        {
            return Err(invalid());
        }
        Ok(json!({"run_id":self.manifest["run_id"],"manifest_sha256":self.manifest_sha256}))
    }
}
