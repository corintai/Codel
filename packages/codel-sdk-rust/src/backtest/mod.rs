//! Deterministic comparisons on Records and frozen Events.
//! Input adapters own preflight validation and publication of complete runs.
mod event;
pub use event::{
    prepare_event_observations, run_continuous, run_events, Commit, EventDiff, EventEvidence,
    EventObservation, EventPlan, EventReply, EventResult, EventRow, EventSide, InitialState,
    InputMode, Matching, StateRead, StateReport,
};
mod stats;
mod supplement;
mod tape;
mod workers;
pub use supplement::{prepare_supplement, FrozenReply, Source, Supplement, SupplementedRow};
pub use workers::{run_supplemented, SupplementOptions};

use crate::{coverage, err, Call, Policy, Record, Result, Value};
use serde::Serialize;
use std::collections::BTreeSet;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy)]
pub struct Plan<'a> {
    pub baseline: &'a Policy,
    pub candidate: &'a Policy,
}

// Identical source may resolve to different calls under different snapshots.
fn same_policy(baseline: &Policy, candidate: &Policy, record: &Record) -> bool {
    baseline.revision() == candidate.revision()
        && baseline.0.catalog_revision == candidate.0.catalog_revision
        && baseline.0.resources.get("graph") == candidate.0.resources.get("graph")
        && baseline.0.resources.get("action") == candidate.0.resources.get("action")
        && baseline.0.runtime_declarations == candidate.0.runtime_declarations
        && baseline.0.types == candidate.0.types
        && baseline.0.feature_types == candidate.0.feature_types
        && baseline.0.feature_inputs == candidate.0.feature_inputs
        && baseline.0.source_timestamps == candidate.0.source_timestamps
        && baseline.0.source_publications == candidate.0.source_publications
        && baseline.0.row_types == candidate.0.row_types
        && baseline.0.access_predicates == candidate.0.access_predicates
        // A plain baseline may have recovered additional types from the tape.
        && record.action_types.iter().all(|(id, fields)| {
            candidate.0.get("action", id).is_ok_and(|decl| {
                fields.iter().all(|(key, ty)| decl["params"][key] == *ty)
            })
        })
}

impl Plan<'_> {
    /// Verify one baseline and compare against frozen observations, without
    /// cloning the tape or constructing aggregate coverage and distributions.
    pub fn compare_record(
        &self,
        record: &Record,
        cancelled: impl Fn() -> bool,
    ) -> Result<Comparison> {
        self.compare_at(0, String::new(), record, false, &cancelled)
    }

    fn compare_at(
        &self,
        index: usize,
        id: String,
        record: &Record,
        candidate_invalid: bool,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Comparison> {
        check(cancelled)?;
        let (before, after) = tape::compare(
            self.baseline,
            self.candidate,
            record,
            None,
            candidate_invalid,
            cancelled,
        )?;
        check(cancelled)?;
        Ok(Comparison::new(
            *self,
            index,
            id,
            record.as_of,
            before,
            after,
        ))
    }
}

/// Keep per-policy numeric checks alongside a decoded row. The input
/// adapter still has the original JSON tokens, which a Value may have lost.
pub struct CheckedRow<T> {
    row: T,
    baseline_invalid: bool,
    candidate_invalid: bool,
    sample: Option<Box<event::sample::Sample>>,
}

impl<T> From<T> for CheckedRow<T> {
    fn from(row: T) -> Self {
        Self {
            row,
            sample: None,
            baseline_invalid: false,
            candidate_invalid: false,
        }
    }
}

impl<T> CheckedRow<T> {
    pub fn from_event(row: T, bytes: &[u8], plan: &EventPlan<'_>) -> Self {
        let invalid = |p: &Policy| p.check_request_numbers(bytes, &["facts"]).is_err();
        Self {
            row,
            sample: None,
            baseline_invalid: plan.baseline.is_some_and(invalid),
            candidate_invalid: invalid(plan.candidate),
        }
    }

    pub fn from_record(row: T, bytes: &[u8], candidate: &Policy) -> Self {
        Self {
            row,
            sample: None,
            baseline_invalid: false,
            candidate_invalid: candidate
                .check_request_numbers(bytes, &["record", "facts"])
                .is_err(),
        }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> CheckedRow<U> {
        CheckedRow {
            row: f(self.row),
            sample: self.sample,
            baseline_invalid: self.baseline_invalid,
            candidate_invalid: self.candidate_invalid,
        }
    }
}

pub struct Row {
    pub id: String,
    pub record: Record,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Error,
    Missing,
    Blocked,
}

#[derive(Serialize, Clone, Debug)]
pub struct Diagnostic {
    pub code: String,
    pub stage: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resource_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidate_indices: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index_source: Option<&'static str>,
}

impl Diagnostic {
    fn missing(call: &Call, indices: Vec<usize>) -> Self {
        Self {
            code: "E_INCOMPARABLE".into(),
            stage: "simulate",
            reason: Some(if indices.is_empty() {
                "unrecorded_call"
            } else {
                "ambiguous_observation"
            }),
            kind: call.kind.clone(),
            resource_id: call.id.clone(),
            candidate_indices: indices,
            blocked_by: None,
            index_source: None,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct EvidenceRef {
    pub source: &'static str,
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classification: Option<&'static str>,
}
impl EvidenceRef {
    fn record(index: usize) -> Self {
        Self {
            source: "record",
            index,
            source_id: None,
            classification: None,
        }
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Evidence {
    pub supplement_used: Vec<usize>,
    pub evidence_used: Vec<EvidenceRef>,
    pub source_substituted: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Side {
    pub status: Status,
    pub observations_used: Vec<usize>,
    pub path: Vec<String>,
    pub hits: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<Value>,
    #[serde(flatten)]
    pub diagnostic: Option<Diagnostic>,
    #[serde(flatten)]
    pub evidence: Option<Evidence>,
}

impl Side {
    fn from_trace(trace: &[Value], observations_used: Vec<usize>) -> Self {
        let hits = trace
            .iter()
            .filter(|e| e["event"] == "rule" && e["data"]["matched"] == true)
            .filter_map(|e| e["data"]["id"].as_str().map(str::to_owned))
            .collect();
        Self {
            status: Status::Ok,
            observations_used,
            path: coverage::path(trace),
            hits,
            decision: None,
            diagnostic: None,
            evidence: None,
        }
    }

    fn invalid_input() -> Self {
        Self::failure(
            vec![],
            vec![],
            Diagnostic {
                code: "E_INPUT_SCHEMA".into(),
                stage: "execute",
                reason: None,
                kind: String::new(),
                resource_id: String::new(),
                candidate_indices: vec![],
                blocked_by: None,
                index_source: None,
            },
        )
    }

    fn complete(record: Record, used: Vec<usize>) -> Self {
        match record.result {
            Ok(decision) => Self {
                decision: Some(decision),
                ..Self::from_trace(&record.trace, used)
            },
            Err(e) => Self::failure(
                record.trace,
                used,
                Diagnostic {
                    code: e.code,
                    stage: "execute",
                    reason: None,
                    kind: String::new(),
                    resource_id: String::new(),
                    candidate_indices: vec![],
                    blocked_by: None,
                    index_source: None,
                },
            ),
        }
    }

    fn failure(trace: Vec<Value>, used: Vec<usize>, diagnostic: Diagnostic) -> Self {
        let status = if diagnostic.reason.is_some() || diagnostic.code == "E_AS_OF_UNAVAILABLE" {
            Status::Missing
        } else {
            Status::Error
        };
        Self {
            status,
            diagnostic: Some(diagnostic),
            ..Self::from_trace(&trace, used)
        }
    }
}

/// Structural comparison shared with historical diff. Do not use fixture
/// equality, which intentionally relaxes numeric representation.
pub fn changed_fields(old: &Value, new: &Value) -> (Vec<&'static str>, Vec<String>) {
    let fields = ["outcome", "reasons", "actions", "set"]
        .into_iter()
        .filter(|k| old.get(k) != new.get(k))
        .collect();
    let keys: BTreeSet<_> = [old, new]
        .into_iter()
        .filter_map(|d| d["set"].as_object())
        .flat_map(|m| m.keys())
        .collect();
    let outputs = keys
        .into_iter()
        .filter(|k| old["set"].get(*k) != new["set"].get(*k))
        .cloned()
        .collect();
    (fields, outputs)
}

#[derive(Serialize, Debug)]
pub struct Diff {
    pub changed: bool,
    pub outcome_changed: bool,
    pub destinations_changed: bool,
    pub fields: Vec<&'static str>,
    pub output_fields: Vec<String>,
    pub path_changed: bool,
    pub hits_changed: bool,
    pub observations_changed: bool,
}

#[derive(Serialize, Debug)]
pub struct Comparison {
    pub schema_version: u32,
    pub index: usize,
    pub id: String,
    pub as_of: i64,
    pub status: &'static str,
    pub baseline: Side,
    pub candidate: Side,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<Diff>,
}

impl Comparison {
    fn new(
        plan: Plan<'_>,
        index: usize,
        id: String,
        as_of: i64,
        baseline: Side,
        candidate: Side,
    ) -> Self {
        let (status, diff) = compare_sides(plan, &baseline, &candidate);
        Self {
            schema_version: SCHEMA_VERSION,
            index,
            id,
            as_of,
            status,
            baseline,
            candidate,
            diff,
        }
    }
}

fn compare_sides(
    plan: Plan<'_>,
    baseline: &Side,
    candidate: &Side,
) -> (&'static str, Option<Diff>) {
    match (&baseline.decision, &candidate.decision) {
        (Some(old), Some(new)) => {
            let (fields, output_fields) = changed_fields(old, new);
            (
                "comparable",
                Some(Diff {
                    changed: old != new,
                    destinations_changed: plan.baseline.destinations(old)
                        != plan.candidate.destinations(new),
                    outcome_changed: old["outcome"] != new["outcome"],
                    fields,
                    output_fields,
                    path_changed: baseline.path != candidate.path,
                    hits_changed: baseline.hits != candidate.hits,
                    observations_changed: baseline.observations_used != candidate.observations_used
                        || candidate
                            .evidence
                            .as_ref()
                            .is_some_and(|e| !e.supplement_used.is_empty()),
                }),
            )
        }
        _ if baseline.status == Status::Error || candidate.status == Status::Error => {
            ("error", None)
        }
        _ if baseline.status == Status::Missing || candidate.status == Status::Missing => {
            ("missing", None)
        }
        _ => ("blocked", None),
    }
}

pub struct RunSummary {
    pub summary: Value,
    pub transitions: Value,
    pub coverage: Value,
}

fn check(cancelled: &impl Fn() -> bool) -> Result<()> {
    if cancelled() {
        return Err(err("E_CANCELLED", "backtest cancelled").stage("evaluate"));
    }
    Ok(())
}

/// Supply prevalidated, uniquely identified rows in input order. The sink
/// sees a private prefix until this returns success. At most one row is in
/// flight, including while the sink blocks. Progress follows sink acceptance.
pub fn run(
    plan: Plan<'_>,
    rows: impl IntoIterator<Item = Result<impl Into<CheckedRow<Row>>>>,
    mut sink: impl FnMut(&Comparison) -> Result<()>,
    mut progress: impl FnMut(usize),
    cancelled: impl Fn() -> bool,
) -> Result<RunSummary> {
    let mut stats = stats::Stats::default();
    let mut rows = rows.into_iter();
    let mut count = 0;
    loop {
        check(&cancelled)?;
        let Some(row) = rows.next() else { break };
        let input = row?.into();
        let Row { id, record } = input.row;
        let row = plan.compare_at(count, id, &record, input.candidate_invalid, &cancelled)?;
        sink(&row)?;
        stats.add(&row);
        count += 1;
        progress(count);
    }
    if count == 0 {
        return Err(err("E_DATASET", "empty backtest").stage("validate"));
    }
    Ok(stats.finish(plan, count))
}
