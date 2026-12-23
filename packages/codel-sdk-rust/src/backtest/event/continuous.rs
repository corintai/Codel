//! Private, per-policy State for ordered Event runs. The evaluator is still
//! responsible for staging, short circuits and the commit boundary.
use super::{
    check, evaluate_row, evidence::invalid, EventPlan, EventResult, EventRow, RunSummary, Stats,
};
use crate::{err, Call, Result, Value};
use codel_lang::{matches_type, text};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    provider: String,
    state: String,
    key: Value,
    value: Value,
    revision: Value,
}

/// Complete snapshot immediately before the first Event. Omitted keys are absent.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitialState {
    schema_version: u32,
    entries: Vec<Entry>,
}

impl InitialState {
    pub fn empty() -> Self {
        Self {
            schema_version: super::SCHEMA_VERSION,
            entries: vec![],
        }
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        codel_lang::strict_json_rows(bytes, "entries").map_err(|_| invalid())
    }

    pub fn validate(&self, plan: &EventPlan<'_>) -> Result<()> {
        self.seed(plan).map(drop)
    }

    fn seed(&self, plan: &EventPlan<'_>) -> Result<Store> {
        if self.schema_version != super::SCHEMA_VERSION {
            return Err(invalid());
        }
        let mut defs = BTreeMap::new();
        for policy in plan.policies() {
            for (id, d) in policy.resources("state") {
                let path = text(&d["key"]);
                let mut field = &policy.0.input;
                for name in path.strip_prefix("facts.").ok_or_else(invalid)?.split('.') {
                    field = &field["fields"][name];
                }
                let key = text(&field["type"]);
                let value = d["value_type"].as_str().ok_or_else(|| {
                    err(
                        "E_BINDING",
                        "continuous State requires value_type or a Catalog",
                    )
                    .stage("validate")
                })?;
                let def = (text(&d["from"]), path, key, value);
                if !matches!(key, "STRING" | "INTEGER")
                    || defs.insert(id, def).is_some_and(|prev| prev != def)
                {
                    return Err(invalid());
                }
            }
        }
        let mut store = Store {
            state_groups: plan.state_groups.clone().unwrap_or_default(),
            ..Store::default()
        };
        for entry in &self.entries {
            let &(provider, _, key, value) = defs.get(&entry.state).ok_or_else(invalid)?;
            if entry.provider != provider
                || !matches_type(&entry.key, key)
                || !matches_type(&entry.value, value)
                || entry.revision.is_null()
            {
                return Err(invalid());
            }
            let address = (
                entry.provider.clone(),
                entry.state.clone(),
                entry.key.clone(),
            );
            // Namespace local revisions separately from caller-supplied tokens.
            let record = Cell {
                value: entry.value.clone(),
                revision: json!(["initial", entry.revision]),
                writer: None,
            };
            if store.cells.insert(address, record).is_some() {
                return Err(invalid());
            }
        }
        Ok(store)
    }
}

impl EventRow {
    /// Continuous runs get all State evidence exclusively from their private stores.
    pub fn validate_continuous(&self, plan: &EventPlan<'_>, previous: Option<i64>) -> Result<()> {
        self.check_order(previous)?;
        self.validate(plan)
    }

    fn check_order(&self, previous: Option<i64>) -> Result<()> {
        if previous.is_some_and(|t| self.as_of < t)
            || self
                .observations
                .iter()
                .any(|e| matches!(e.observation.call.kind.as_str(), "state" | "commit"))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct StateRead {
    pub state: String,
    pub writer_index: Option<usize>,
}

#[derive(Debug, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Commit {
    #[default]
    NotAttempted,
    Committed,
    Rejected,
}

#[derive(Default, Debug, Serialize)]
pub struct StateReport {
    pub reads: Vec<StateRead>,
    pub staged: Vec<String>,
    pub commit: Commit,
}

type Address = (String, String, Value);

#[derive(Clone)]
struct Cell {
    value: Value,
    revision: Value,
    writer: Option<usize>,
}

#[derive(Default, Clone)]
pub(super) struct Store {
    cells: HashMap<Address, Cell>,
    state_groups: BTreeMap<String, String>,
    pub(super) blocked: Option<String>,
}

#[derive(Default)]
pub(super) struct Transaction {
    pub(super) report: StateReport,
    pub(super) writes: HashMap<Address, Value>,
}

fn fault() -> crate::Error {
    err("E_STATE_COMMIT", "private State store failed").stage("evaluate")
}

impl Store {
    // An outer error terminates the entire run. Only confirmed rejections
    // are delivered as inner errors to the simulated policy.
    pub(super) fn answer(
        &mut self,
        index: usize,
        tx: &mut Transaction,
        call: &Call,
    ) -> Result<Result<Value>> {
        if call.kind == "state" {
            let current =
                self.cells
                    .get(&(call.binding.clone(), call.id.clone(), call.args.clone()));
            tx.report.reads.push(StateRead {
                state: call.id.clone(),
                writer_index: current.and_then(|c| c.writer),
            });
            return Ok(Ok(match current {
                Some(c) => json!({"found":true,"revision":c.revision,"value":c.value}),
                None => json!({"found":false}),
            }));
        }
        let batch = call
            .args
            .as_array()
            .filter(|b| !b.is_empty())
            .ok_or_else(fault)?;
        let mut pending = HashMap::new();
        tx.report.commit = Commit::Rejected;
        fn group_of<'a>(groups: &'a BTreeMap<String, String>, provider: &'a str) -> &'a str {
            groups.get(provider).map(String::as_str).unwrap_or(provider)
        }
        let first_group = group_of(&self.state_groups, text(&batch[0]["from"]));
        for write in batch {
            if group_of(&self.state_groups, text(&write["from"])) != first_group {
                return Ok(Err(err(
                    "E_STATE_ROUTE",
                    "State writes span multiple providers",
                )));
            }
            let address = (
                text(&write["from"]).to_owned(),
                text(&write["id"]).to_owned(),
                write["key"].clone(),
            );
            let baseline = &write["baseline"];
            let matches = match self.cells.get(&address) {
                Some(cell) => baseline["found"] == true && cell.revision == baseline["revision"],
                None => baseline["found"] == false,
            };
            if !matches {
                return Ok(Err(err("E_STATE_CONFLICT", "State baseline changed")));
            }
            if pending.insert(address, write["value"].clone()).is_some() {
                return Err(fault());
            }
        }
        // Validate the complete batch before updating any key. No callbacks
        // or fallible operations are permitted during publication.
        self.cells.try_reserve(pending.len()).map_err(|_| fault())?;
        for (address, value) in &pending {
            self.cells.insert(
                address.clone(),
                Cell {
                    value: value.clone(),
                    revision: json!(["row", index]),
                    writer: Some(index),
                },
            );
        }
        tx.writes = pending;
        tx.report.commit = Commit::Committed;
        Ok(Ok(json!({"committed":true})))
    }
}

/// Execute preflighted, uniquely identified Events in order. As with
/// run_events, discard any private sink prefix on failure or cancellation.
pub fn run_continuous(
    plan: EventPlan<'_>,
    initial: &InitialState,
    rows: impl IntoIterator<Item = Result<EventRow>>,
    mut sink: impl FnMut(&EventResult) -> Result<()>,
    mut progress: impl FnMut(usize),
    cancelled: impl Fn() -> bool,
) -> Result<RunSummary> {
    if plan.workers != 1 {
        return Err(err("E_USAGE", "continuous mode requires one worker").stage("arguments"));
    }
    let candidate = initial.seed(&plan)?;
    let mut stores = (plan.baseline.map(|_| candidate.clone()), candidate);
    let mut stats = Stats::default();
    let mut previous = None;
    let mut count = 0;
    for row in rows {
        check(&cancelled)?;
        let row = row?;
        row.check_order(previous)?;
        previous = Some(row.as_of);
        let result = evaluate_row(&plan, count, row, Some(&mut stores), &cancelled)?;
        check(&cancelled)?;
        sink(&result)?;
        stats.add_event(&result);
        count += 1;
        progress(count);
    }
    check(&cancelled)?;
    if count == 0 {
        return Err(invalid());
    }
    let excluded = stats.excluded(plan.baseline.is_some());
    let mut reports = stats.finish_events(&plan, count);
    // Event time and file order alone never prove a complete write history.
    reports.summary["history"] = json!("assumed_scenario");
    reports.summary["excluded"] = json!(excluded);
    reports.summary["denominator"] = json!(count - excluded);
    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(args: Value) -> Call {
        Call {
            kind: "commit".into(),
            id: String::new(),
            binding: String::new(),
            declaration: Value::Null,
            args,
            as_of: 1000,
        }
    }

    #[test]
    fn conflict_in_second_write_preserves_both_values_and_writers() {
        let mut store = Store::default();
        let mut batch = json!([
            {"id":"a","from":"db","baseline":{"found":false},"key":"k","value":1},
            {"id":"b","from":"db","baseline":{"found":false},"key":"k","value":2}
        ]);
        store
            .answer(0, &mut Transaction::default(), &commit(batch.clone()))
            .unwrap()
            .unwrap();
        for write in batch.as_array_mut().unwrap() {
            write["baseline"] = json!({"found":true,"revision":["row",0]});
            write["value"] = json!(3);
        }
        batch[1]["baseline"]["revision"] = json!("wrong");
        let mut tx = Transaction::default();
        let error = store
            .answer(1, &mut tx, &commit(batch))
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, "E_STATE_CONFLICT");
        assert_eq!(tx.report.commit, Commit::Rejected);
        assert!(tx.writes.is_empty());
        for (id, value) in [("a", 1), ("b", 2)] {
            let current = &store.cells[&("db".into(), id.into(), json!("k"))];
            assert_eq!(current.value, value);
            assert_eq!(current.writer, Some(0));
            assert_eq!(current.revision, json!(["row", 0]));
        }
    }

    #[test]
    fn malformed_commit_is_fatal_instead_of_a_simulated_rejection() {
        let error = Store::default()
            .answer(0, &mut Transaction::default(), &commit(Value::Null))
            .unwrap_err();
        assert_eq!(error.code, "E_STATE_COMMIT");
    }
}
