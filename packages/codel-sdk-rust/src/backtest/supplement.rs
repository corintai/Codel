//! Candidate-only evidence. No provider is installed during comparison.
use super::{Plan, Row};
use crate::{err, Call, Observation, Policy, Record, Result, Value};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Historical,
    Mock,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Supplement {
    pub source: Source,
    pub source_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_at: Option<i64>,
    pub observation: Observation,
}

/// A frozen response for preparation. The adapter supplies the exact Call.
pub struct FrozenReply {
    pub source: Source,
    pub source_id: String,
    pub available_at: Option<i64>,
    pub response: Result<Value>,
}

pub struct SupplementedRow {
    pub row: Row,
    pub observations: Vec<Supplement>,
}

fn resource_kind(call: &Call) -> &str {
    if call.kind == "lookup" {
        "feature"
    } else {
        &call.kind
    }
}

// Check the compiled resource, never a parallel marker provided by the file.
pub(super) fn eligible(policy: &Policy, call: &Call) -> bool {
    let Ok(d) = policy.0.get(resource_kind(call), &call.id) else {
        return false;
    };
    if call.kind == "graph" {
        return d["from"] == call.binding
            && policy.0.external_calls().any(|(s, _)| {
                let mut expected = d.clone();
                expected["hops"] = s["hops"].clone();
                s["graph"] == call.id && call.declaration == expected
            })
            && (call.args.is_string() || call.args.is_i64());
    }
    if d["from"] != call.binding || *d != call.declaration {
        return false;
    }
    let args = &call.args;
    match call.kind.as_str() {
        "lookup" => d["type"] == "LOOKUP" && args.get("key").is_some() && args["field"].is_string(),
        "feature" => {
            let mut contract = serde_json::json!({});
            policy
                .0
                .bind_query_args(&call.id, &call.binding, &mut contract);
            args.as_object()
                .is_some_and(|o| o.len() == 3 + codel_lang::pairs(&contract).count())
                && codel_lang::pairs(&contract).all(|(k, v)| args.get(k) == Some(v))
                && matches!(d["type"].as_str(), Some("AGGREGATION" | "TEMPORAL"))
                && args.get("dimension").is_some()
                && args["filters"].is_array()
                && args.get("window_seconds").is_some()
        }
        "model" => args.as_object().is_some_and(|params| {
            policy.0.external_calls().any(|(s, _)| {
                s["model"] == call.id
                    && params.len() == codel_lang::pairs(&s["params"]).count()
                    && params.keys().all(|k| s["params"].get(k).is_some())
            })
        }),
        "list" => !args.is_object() && !args.is_array(),
        "service" => args["operation"].as_str().is_some_and(|op| {
            d["operations"][op]["parallel"] == true && args["params"].is_object()
        }),
        _ => false,
    }
}

pub(super) fn valid_reply(call: &Call, observation: &Observation) -> bool {
    let d = &call.declaration;
    let v = match &observation.response {
        Err(e) => return !e.code.trim().is_empty(),
        Ok(v) => v,
    };
    match call.kind.as_str() {
        "feature" => {
            if ["timestamp", "input_type"]
                .iter()
                .any(|k| matches!((call.args.get(*k), v.get(*k)), (Some(a), Some(b)) if a != b))
            {
                return false;
            }
            codel_engine::feature_rows(v).is_ok_and(|(_, rows)| rows.iter().all(Value::is_object))
                || (d["type"] == "AGGREGATION"
                    && codel_engine::validate_aggregate_response(codel_lang::text(&d["method"]), v)
                        .is_ok())
        }
        "lookup" => match v["found"].as_bool() {
            Some(true) => v.get("value").is_some(),
            Some(false) => v.get("value").is_none(),
            None => false,
        },
        "service" => {
            if !v["status"]
                .as_u64()
                .is_some_and(|n| (100..=599).contains(&n))
            {
                return false;
            }
            codel_engine::validate_service_wire(v, None).is_ok()
        }
        "model" => {
            v.as_object().is_some_and(|obj| {
                !obj.is_empty()
                    && obj.values().all(|x| {
                        !x.is_null()
                            && !x.is_object()
                            && !x.is_array()
                            && codel_lang::matches_type(x, codel_lang::scalar_type(x))
                    })
            }) && codel_lang::pairs(&d["fields"])
                .all(|(k, t)| codel_lang::matches_type(&v[k], codel_lang::text(t)))
        }
        "list" => {
            v.is_boolean()
                || v.as_array()
                    .is_some_and(|a| crate::StaticList::new(a.clone()).is_ok())
        }
        "graph" => {
            v["complete"] == false
                || (v["complete"] == true
                    && v["count"]
                        .as_u64()
                        .is_some_and(|n| n <= codel_lang::MAX_INT as u64))
        }
        _ => false,
    }
}

// The wire declaration must identify the effective contract when a legacy
// source call could refer to two distinct projections. Reply contents are
// never evidence of which projection produced them.
pub(super) fn projection_field(call: &Call) -> Option<&'static str> {
    match call.kind.as_str() {
        "list" => Some("match_type"),
        "model" => Some("fields"),
        "state" => Some("value_type"),
        _ => None,
    }
}

pub(super) fn ambiguous_projection<'a>(plan: Plan<'a>, call: &Call) -> bool {
    if call.kind == "graph" {
        if call.declaration.get("relation").is_some() && call.declaration.get("target").is_some() {
            return false;
        }
        let proj = |policy: &'a Policy| {
            let d = policy.0.get("graph", &call.id).ok()?;
            if d["from"] != call.binding {
                return None;
            }
            Some((d.get("relation")?, d.get("target")?))
        };
        return matches!((proj(plan.baseline), proj(plan.candidate)), (Some(a), Some(b)) if a != b);
    }
    let Some(field) = projection_field(call) else {
        return false;
    };
    if call.declaration.get(field).is_some() {
        return false;
    }
    let projection = |policy: &'a Policy| {
        let d = policy.0.get(&call.kind, &call.id).ok()?;
        d.get(field).filter(|_| d["from"] == call.binding)
    };
    matches!((projection(plan.baseline),projection(plan.candidate)), (Some(a), Some(b)) if a != b)
}

impl Supplement {
    /// Check both projections before admitting even an unused observation.
    pub fn validate_for_plan(&self, plan: Plan<'_>, as_of: i64, allow_mock: bool) -> Result<()> {
        if ambiguous_projection(plan, &self.observation.call) {
            return Err(err("E_DATASET", "ambiguous supplemental declaration").stage("validate"));
        }
        self.validate(plan.candidate, as_of, allow_mock)
    }

    /// Validate the candidate in isolation. Use validate_for_plan for paired runs.
    pub fn validate(&self, candidate: &Policy, as_of: i64, allow_mock: bool) -> Result<()> {
        let call = candidate.resolve_observation(&self.observation, false);
        let permitted = match self.source {
            Source::Historical => self.available_at.is_some_and(|t| t <= as_of),
            Source::Mock => allow_mock && self.available_at.is_none(),
        };
        let service_ok = if call.kind == "service" {
            let expected = call.args["operation"].as_str().and_then(|op| {
                candidate
                    .0
                    .service_responses
                    .get(&(call.id.clone(), op.to_owned()))
            });
            self.observation
                .response
                .as_ref()
                .ok()
                .is_none_or(|v| codel_engine::validate_service_wire(v, expected).is_ok())
        } else {
            true
        };
        if !permitted
            || self.source_id.trim().is_empty()
            || call.as_of != as_of
            || !eligible(candidate, &call)
            || !valid_reply(&call, &self.observation)
            || !service_ok
        {
            return Err(err("E_DATASET", "invalid supplemental observation").stage("validate"));
        }
        Ok(())
    }

    pub(super) fn classification(&self, base: &Policy, record: &Record) -> &'static str {
        let call = &self.observation.call;
        match base.0.get(resource_kind(call), &call.id) {
            Err(_) => "added",
            Ok(d) => {
                let mut decl = call.declaration.clone();
                if call.kind == "graph" {
                    if let Some(obj) = decl.as_object_mut() {
                        obj.remove("hops");
                    }
                }
                if *d != decl
                    || record.observations.iter().any(|o| {
                        o.call.kind == call.kind && o.call.id == call.id && o.call != *call
                    })
                {
                    "substitution"
                } else {
                    "newly_reached"
                }
            }
        }
    }
}

/// Drive the candidate over an immutable snapshot during preparation only.
/// Return None for unknown evidence. The adapter stops at the first gap and
/// never requests an already recorded call, a write, or a State operation.
/// The host is responsible for proving snapshot visibility and completeness.
pub fn prepare_supplement(
    plan: Plan<'_>,
    record: &Record,
    allow_mock: bool,
    mut resolve: impl FnMut(&Call) -> Result<Option<FrozenReply>>,
) -> Result<Vec<Supplement>> {
    let resolved = plan.baseline.resolved_record(record);
    let record = resolved.as_ref();
    codel_engine::replay_traced(&plan.baseline.0, record, || false)?;
    let mut extra = Vec::new();
    if super::same_policy(plan.baseline, plan.candidate) {
        return Ok(extra);
    }
    let mut cursor = super::tape::Cursor::default();
    let mut gap = false;
    let outcome = codel_engine::evaluate_tape(&plan.candidate.0, record, false, |calls| {
        for call in calls {
            if record.observations.iter().any(|o| o.call == *call) {
                continue;
            }
            let reply = if eligible(plan.candidate, call) {
                resolve(call)?
            } else {
                None
            };
            let Some(reply) = reply else {
                // Retain earlier frozen replies so comparison can identify
                // the actual gap. The group consumes no indices on failure.
                gap = true;
                return Err(err("E_INCOMPARABLE", "unavailable read"));
            };
            let item = Supplement {
                source: reply.source,
                source_id: reply.source_id,
                available_at: reply.available_at,
                observation: Observation {
                    call: call.clone(),
                    response: reply.response,
                },
            };
            item.validate_for_plan(plan, record.as_of, allow_mock)?;
            if extra.iter().any(|prev| {
                prev.observation.call == item.observation.call && prev.source != item.source
            }) {
                return Err(err(
                    "E_DATASET",
                    "cannot mix Mock and Historical observations for the same call",
                ));
            }
            extra.push(item);
        }
        cursor
            .resolve(&record.observations, Some(&extra), calls)
            .map_err(|d| {
                gap = true;
                err(d.code.as_str(), "unresolved observation")
            })
    });
    if let Err((error, _)) = outcome {
        if !gap {
            return Err(*error);
        }
    }
    if !gap {
        let mut check_cursor = super::tape::Cursor::default();
        codel_engine::evaluate_tape(&plan.candidate.0, record, false, |calls| {
            check_cursor
                .resolve(&record.observations, Some(&extra), calls)
                .map_err(|d| err(d.code.as_str(), "unresolved observation"))
        })
        .map_err(|(error, _)| *error)?;
    }
    Ok(extra)
}
