//! Independent simulations over frozen event data. Only the preparation
//! adapter may consult a resolver. Evaluation sees immutable observations.
mod evidence;
mod matcher;
mod prepare;
pub use prepare::{prepare_event_observations, EventReply};

use super::{
    check, compare_sides, stats::Stats, workers, Diff, Plan, RunSummary, Side, Source, Status,
    SCHEMA_VERSION,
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
    #[serde(skip_serializing_if = "Option::is_none")]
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
}
#[derive(Debug, Serialize)]
pub struct EventDiff {
    #[serde(flatten)]
    pub decision: Diff,
    pub source_substituted: bool,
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
    policy: &Policy,
    row: &EventRow,
    positions: &evidence::Positions<'_>,
    cancelled: &impl Fn() -> bool,
) -> Result<EventSide> {
    check(cancelled)?;
    let (facts, input_fields) = input(policy, &row.facts, plan.input_mode);
    let mut cursor = matcher::Cursor::default();
    let mut gap = None;
    let run = codel_engine::evaluate_event(
        &policy.0,
        facts,
        row.as_of,
        plan.limits.clone(),
        true,
        |calls| {
            check(cancelled)?;
            cursor
                .resolve(&row.observations, positions, calls)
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
            let item = &row.observations[index];
            EventEvidence {
                index,
                source: item.source,
                source_id: item.source_id.clone(),
                matching: item.matching,
            }
        })
        .collect();
    let result = match run {
        Ok(record) => Side::complete(record, cursor.used),
        Err((error, trace)) => Side::failure(trace, cursor.used, gap.ok_or(*error)?),
    };
    Ok(EventSide {
        result,
        input_fields,
        evidence_used,
    })
}

/// Supply preflighted rows with unique IDs. As with Record runs, the caller
/// must discard any private sink prefix on failure or cancellation.
pub fn run_events(
    plan: EventPlan<'_>,
    rows: impl IntoIterator<Item = Result<EventRow>>,
    mut sink: impl FnMut(&EventResult) -> Result<()>,
    mut progress: impl FnMut(usize),
    cancelled: impl Fn() -> bool + Sync,
) -> Result<RunSummary> {
    let mut stats = Stats::default();
    let count = workers::ordered(
        plan.workers,
        rows,
        |index, row| {
            let positions = row.index(&plan)?;
            let baseline = plan
                .baseline
                .map(|policy| evaluate_side(&plan, policy, &row, &positions, &cancelled))
                .transpose()?;
            let candidate = evaluate_side(&plan, plan.candidate, &row, &positions, &cancelled)?;
            let (status, diff) = if let Some(base) = &baseline {
                let (status, diff) = compare_sides(&base.result, &candidate.result);
                (
                    status,
                    diff.map(|decision| EventDiff {
                        source_substituted: evidence::substituted(
                            &row.observations,
                            &base.result.observations_used,
                            &candidate.result.observations_used,
                        ),
                        decision,
                    }),
                )
            } else {
                (
                    match candidate.result.status {
                        Status::Ok => "ok",
                        Status::Error => "error",
                        Status::Missing => "missing",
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
                baseline,
                candidate,
                diff,
            })
        },
        |result| {
            sink(result)?;
            if let Some(base) = &result.baseline {
                stats.add_pair(
                    &base.result,
                    &result.candidate.result,
                    result.status,
                    result.diff.as_ref().map(|d| &d.decision),
                );
            } else {
                stats.add_single(&result.candidate.result);
            }
            progress(result.index + 1);
            Ok(())
        },
        &cancelled,
    )?;
    Ok(match plan.baseline {
        Some(baseline) => stats.finish(
            Plan {
                baseline,
                candidate: plan.candidate,
            },
            count,
        ),
        None => stats.finish_single(plan.candidate, count),
    })
}
