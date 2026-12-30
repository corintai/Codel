//! Simulations over frozen event data. Only the preparation
//! adapter may consult a resolver. Evaluation sees immutable observations.
mod continuous;
pub use continuous::{run_continuous, Commit, InitialState, StateRead, StateReport};
use continuous::{Store, Transaction};
mod evidence;
mod matcher;
mod prepare;
pub(super) mod sample;
pub use prepare::{prepare_event_observations, EventReply};

use super::{
    check, compare_sides, stats::Stats, workers, CheckedRow, Diff, Plan, RunSummary, Side, Source,
    Status, SCHEMA_VERSION,
};
use crate::{err, ExecutionLimits, Observation, Policy, Result, Value};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    #[default]
    Strict,
    Project,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Matching {
    #[default]
    Ordered,
    Snapshot,
}

#[derive(Clone, Debug)]
pub struct EventPlan<'a> {
    pub candidate: &'a Policy,
    pub baseline: Option<&'a Policy>,
    pub limits: ExecutionLimits,
    pub input_mode: InputMode,
    pub allow_mock: bool,
    pub workers: usize,
    /// Optional logical State store names mapped to opaque transaction groups.
    pub state_groups: Option<std::collections::BTreeMap<String, String>>,
}

impl<'a> EventPlan<'a> {
    pub fn new(candidate: &'a Policy) -> Self {
        Self {
            candidate,
            baseline: None,
            limits: ExecutionLimits::default(),
            input_mode: InputMode::Strict,
            allow_mock: false,
            workers: 1,
            state_groups: None,
        }
    }
    fn policies(&self) -> impl Iterator<Item = &Policy> {
        self.baseline
            .into_iter()
            .chain(std::iter::once(self.candidate))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventObservation {
    pub source: Source,
    pub source_id: String,
    #[serde(
        default,
        deserialize_with = "super::supplement::timestamp",
        skip_serializing_if = "Option::is_none"
    )]
    pub available_at: Option<i64>,
    #[serde(default)]
    pub matching: Matching,
    pub observation: Observation,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventRow {
    pub id: String,
    pub as_of: i64,
    pub facts: Value,
    pub observations: Vec<EventObservation>,
}

#[derive(Debug, Serialize)]
pub struct EventEvidence {
    pub index: usize,
    pub source: Source,
    pub source_id: String,
    pub matching: Matching,
}
#[derive(Debug, Serialize)]
pub struct EventSide {
    #[serde(flatten)]
    pub result: Side,
    pub input_fields: Vec<String>,
    pub evidence_used: Vec<EventEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<StateReport>,
}
#[derive(Debug, Serialize)]
pub struct EventDiff {
    #[serde(flatten)]
    pub decision: Diff,
    pub source_substituted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub writes_changed: Option<bool>,
}
#[derive(Debug, Serialize)]
pub struct EventResult {
    pub schema_version: u32,
    pub index: usize,
    pub id: String,
    pub as_of: i64,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline: Option<EventSide>,
    pub candidate: EventSide,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<EventDiff>,
}

fn input(policy: &Policy, raw: &Value, mode: InputMode) -> (Value, Vec<String>) {
    fn visit(
        data: &mut Value,
        schema: &Value,
        project: bool,
        parent: &str,
        paths: &mut Vec<String>,
    ) {
        let Some(fields) = data.as_object_mut() else {
            return;
        };
        if project {
            fields.retain(|key, _| schema.get(key).is_some());
        }
        for (key, value) in fields {
            let token = key.replace('~', "~0").replace('/', "~1");
            let path = format!("{parent}/{token}");
            let decl = &schema[key];
            if !project || decl["type"] == "OBJECT" {
                visit(value, &decl["fields"], project, &path, paths);
            }
            paths.push(path);
        }
    }
    let mut facts = raw.clone();
    let mut paths = Vec::new();
    visit(
        &mut facts,
        &policy.0.input["fields"],
        mode == InputMode::Project,
        "",
        &mut paths,
    );
    paths.sort();
    (facts, paths)
}

fn evaluate_side(
    plan: &EventPlan<'_>,
    side: (&Policy, bool, &Value),
    row: &EventRow,
    evidence: (&evidence::Positions<'_>, Option<&mut sample::Sample>),
    cancelled: &impl Fn() -> bool,
    index: usize,
    mut store: Option<&mut Store>,
) -> Result<(EventSide, Transaction)> {
    check(cancelled)?;
    let (policy, invalid, raw_facts) = side;
    let (facts, input_fields) = input(policy, raw_facts, plan.input_mode);
    let mut tx = Transaction::default();
    if let Some(blocker) = store.as_deref().and_then(|s| s.blocked.as_ref()) {
        let result = Side {
            status: Status::Blocked,
            diagnostic: Some(super::Diagnostic {
                code: "E_BLOCKED".into(),
                stage: "simulate",
                reason: Some("blocked_by_missing_state"),
                blocked_by: Some(blocker.clone()),
                kind: String::new(),
                resource_id: String::new(),
                candidate_indices: vec![],
                index_source: None,
            }),
            ..Side::from_trace(&[], vec![])
        };
        return Ok((
            EventSide {
                result,
                input_fields: vec![],
                evidence_used: vec![],
                state: Some(StateReport::default()),
            },
            tx,
        ));
    }
    if invalid {
        return Ok((
            EventSide {
                result: Side::invalid_input(),
                input_fields,
                evidence_used: vec![],
                state: store.is_some().then(StateReport::default),
            },
            tx,
        ));
    }
    let (positions, mut sample) = evidence;
    let mut cursor = matcher::Cursor::default();
    let mut gap = None;
    let run = codel_engine::evaluate_event(
        &policy.0,
        facts,
        row.as_of,
        plan.limits.clone(),
        row.observations.iter().map(|item| &item.observation),
        true,
        |calls| {
            check(cancelled)?;
            if let Some(state) = store.as_deref_mut() {
                if let [call] = calls {
                    if matches!(call.kind.as_str(), "state" | "commit") {
                        return Ok(vec![state.answer(index, &mut tx, call)?]);
                    }
                }
            }
            match sample.as_deref_mut() {
                Some(s) => s.resolve(plan, policy, calls, &mut cursor.used),
                None => cursor.resolve(&row.observations, positions, calls),
            }
            .map_err(|d| {
                gap = Some(*d);
                err("E_INCOMPARABLE", "unresolved event observation")
            })
        },
    );
    let evidence_used = cursor
        .used
        .iter()
        .map(|&index| {
            let item = &sample
                .as_ref()
                .map_or(&row.observations, |s| &s.observations)[index];
            EventEvidence {
                index,
                source: item.source,
                source_id: item.source_id.clone(),
                matching: item.matching,
            }
        })
        .collect();
    if store.is_some() {
        let trace = match &run {
            Ok(record) => &record.trace,
            Err((_, trace)) => trace,
        };
        tx.report.staged = trace
            .iter()
            .filter(|e| e["event"] == "staged")
            .filter_map(|e| e["data"].as_str().map(str::to_owned))
            .collect();
    }
    let result = match run {
        Ok(record) => Side::complete(record, cursor.used),
        Err((error, trace)) => Side::failure(trace, cursor.used, gap.ok_or(*error)?),
    };
    let state = if let Some(store) = store {
        if result.status == Status::Missing {
            store.blocked = Some(row.id.clone());
        }
        Some(std::mem::take(&mut tx.report))
    } else {
        None
    };
    Ok((
        EventSide {
            result,
            input_fields,
            evidence_used,
            state,
        },
        tx,
    ))
}

fn evaluate_row(
    plan: &EventPlan<'_>,
    index: usize,
    checked: CheckedRow<EventRow>,
    stores: Option<&mut (Option<Store>, Store)>,
    cancelled: &impl Fn() -> bool,
) -> Result<EventResult> {
    let row = checked.row;
    let mut sample = checked.sample;
    if sample.is_some() && !row.observations.is_empty() {
        return Err(evidence::invalid());
    }
    let [baseline_positions, candidate_positions] = row.index(plan)?;
    let (left, right) = match stores {
        Some((b, c)) => (b.as_mut(), Some(c)),
        None => (None, None),
    };
    let baseline = plan
        .baseline
        .map(|p| {
            evaluate_side(
                plan,
                (p, checked.baseline_invalid, &row.facts),
                &row,
                (&baseline_positions, sample.as_deref_mut()),
                cancelled,
                index,
                left,
            )
        })
        .transpose()?;
    let candidate_facts = sample.as_mut().and_then(|s| s.candidate_facts.take());
    let (candidate, tx) = evaluate_side(
        plan,
        (
            plan.candidate,
            checked.candidate_invalid,
            candidate_facts.as_ref().unwrap_or(&row.facts),
        ),
        &row,
        (&candidate_positions, sample.as_deref_mut()),
        cancelled,
        index,
        right,
    )?;
    let (status, diff) = if let Some((base, other)) = &baseline {
        let (status, diff) = compare_sides(
            Plan {
                baseline: plan.baseline.expect("paired event"),
                candidate: plan.candidate,
            },
            &base.result,
            &candidate.result,
        );
        (
            status,
            diff.map(|decision| EventDiff {
                source_substituted: evidence::substituted(
                    sample
                        .as_ref()
                        .map_or(&row.observations, |s| &s.observations),
                    &base.result.observations_used,
                    &candidate.result.observations_used,
                ),
                writes_changed: candidate.state.as_ref().map(|_| other.writes != tx.writes),
                decision,
            }),
        )
    } else {
        (
            match candidate.result.status {
                Status::Ok => "ok",
                Status::Error => "error",
                Status::Missing => "missing",
                Status::Blocked => "blocked",
            },
            None,
        )
    };
    Ok(EventResult {
        schema_version: SCHEMA_VERSION,
        index,
        id: row.id,
        as_of: row.as_of,
        status,
        baseline: baseline.map(|(b, _)| b),
        candidate,
        diff,
    })
}

impl Stats {
    fn add_event(&mut self, result: &EventResult) {
        if let Some(diff) = &result.diff {
            self.writes_changed += usize::from(diff.writes_changed == Some(true));
            self.source_substituted += usize::from(diff.source_substituted);
        }
        if let Some(base) = &result.baseline {
            self.add_pair(
                &base.result,
                &result.candidate.result,
                result.status,
                result.diff.as_ref().map(|d| &d.decision),
            );
        } else {
            self.add_single(&result.candidate.result);
        }
    }
    fn finish_events(self, plan: &EventPlan<'_>, count: usize) -> RunSummary {
        match plan.baseline {
            Some(baseline) => {
                let substituted = self.source_substituted;
                let mut reports = self.finish(
                    Plan {
                        baseline,
                        candidate: plan.candidate,
                    },
                    count,
                );
                reports.summary["source_substituted"] = serde_json::json!(substituted);
                reports
            }
            None => self.finish_single(plan.candidate, count),
        }
    }
}

/// Supply preflighted rows with unique IDs. As with Record runs, the caller
/// must discard any private sink prefix on failure or cancellation.
pub fn run_events(
    plan: EventPlan<'_>,
    rows: impl IntoIterator<Item = Result<impl Into<CheckedRow<EventRow>>>>,
    mut sink: impl FnMut(&EventResult) -> Result<()>,
    mut progress: impl FnMut(usize),
    cancelled: impl Fn() -> bool + Sync,
) -> Result<RunSummary> {
    let mut stats = Stats::default();
    let count = workers::ordered(
        plan.workers,
        rows.into_iter().map(|r| r.map(Into::into)),
        |index, row| evaluate_row(&plan, index, row, None, &cancelled),
        |result| {
            sink(result)?;
            stats.add_event(result);
            progress(result.index + 1);
            Ok(())
        },
        &cancelled,
    )?;
    Ok(stats.finish_events(&plan, count))
}
