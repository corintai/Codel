//! Candidate-only evidence. No provider is installed during comparison.
use super::{Plan, Row};
use crate::{err, Call, Observation, Policy, Record, Result, Value};
use codel_lang::{matches_type, scalar_type, text, Expression, Operator, RowPredicate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Historical,
    Mock,
    /// Unverified scenario response, never allowed in an evidence file.
    Sample,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Supplement {
    pub source: Source,
    pub source_id: String,
    #[serde(
        default,
        deserialize_with = "timestamp",
        skip_serializing_if = "Option::is_none"
    )]
    pub available_at: Option<i64>,
    pub observation: Observation,
}

// An omitted timestamp is valid for mocks. Explicit null is never an integer.
pub(super) fn timestamp<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<i64>, D::Error> {
    i64::deserialize(d).map(Some)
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

pub(super) fn scalar(v: &Value) -> bool {
    !v.is_null() && !v.is_object() && !v.is_array() && matches_type(v, scalar_type(v))
}

fn valid_lookup(call: &Call) -> bool {
    let lookup = &call.declaration["lookup"];
    let field = codel_lang::lookup_field(&call.id, lookup);
    let key = &call.args["key"];
    let expected = &lookup["equals"];
    call.args.as_object().is_some_and(|o| o.len() == 2)
        && call.args["field"] == field
        && expected.as_object().is_some_and(|fields| {
            key.as_object()
                .is_some_and(|k| k.keys().eq(fields.keys()) && k.values().all(scalar))
        })
}

// Check the operand's type independently of its value. A well-typed call
// from a different request is valid evidence, but won't match this request.
fn valid_operand(policy: &Policy, pred: &RowPredicate, value: &Value) -> bool {
    let ty = match &pred.operand {
        Expression::FieldAccess(path) => {
            let mut field = &policy.0.input;
            for part in path.iter().skip(1) {
                if part.starts_with('[') {
                    break;
                }
                field = &field["fields"][part];
            }
            if field["type"] == "ARRAY" {
                text(&field["items"])
            } else {
                text(&field["type"])
            }
        }
        Expression::Literal(Value::Array(items)) => {
            let Some(first) = items.first() else {
                return value.as_array().is_some_and(Vec::is_empty);
            };
            if first.is_number() {
                "NUMBER"
            } else {
                scalar_type(first)
            }
        }
        Expression::Literal(v) => scalar_type(v),
        Expression::Unary(codel_lang::UnaryOperator::Negate, inner) => match inner.as_ref() {
            Expression::Literal(v) => scalar_type(v),
            _ => return false,
        },
        _ => return false,
    };
    match pred.op {
        Operator::In | Operator::NotIn => value.as_array().is_some_and(|items| {
            items
                .iter()
                .all(|item| scalar(item) && matches_type(item, ty))
        }),
        // The compiler has already checked literal regexes. Only compile
        // dynamic patterns or evidence containing a different pattern.
        Operator::Regex => value.as_str().is_some_and(|pattern| {
            matches!(&pred.operand, Expression::Literal(v) if v == value)
                || codel_lang::compile_regex(pattern).is_ok()
        }),
        Operator::StartsWith | Operator::EndsWith => value.is_string(),
        Operator::Lt | Operator::Le | Operator::Gt | Operator::Ge => {
            value.is_number() && matches_type(value, ty)
        }
        Operator::Eq | Operator::Ne => matches_type(value, ty),
        Operator::Contains | Operator::NotContains => scalar(value) && matches_type(value, ty),
        _ => false,
    }
}

fn valid_query(policy: &Policy, call: &Call) -> bool {
    let Some(query) = policy.0.queries.get(&call.id) else {
        return false;
    };
    let Some(filters) = call.args["filters"].as_array() else {
        return false;
    };
    let bounds = call.args.get("window_bounds");
    match (query.window.filter(|w| w.is_civil()), bounds) {
        (Some(w), Some(value)) if crate::WindowBounds::recorded(w, call.as_of, value).is_ok() => (),
        (None, None) => (),
        _ => return false,
    }
    scalar(&call.args["dimension"])
        && call.args["window_seconds"] == serde_json::json!(query.window_seconds())
        && filters.len() == query.predicates.len()
        && filters.iter().zip(&query.predicates).all(|(f, pred)| {
            f.as_array().is_some_and(|v| v.len() == 3)
                && f[0] == serde_json::json!(pred.path)
                && f[1] == format!("{:?}", pred.op)
                && valid_operand(policy, pred, &f[2])
        })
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
            && (call.args.is_string() || call.args.is_i64())
            && scalar(&call.args);
    }
    if d["from"] != call.binding || *d != call.declaration {
        return false;
    }
    let args = &call.args;
    match call.kind.as_str() {
        "lookup" => d["type"] == "LOOKUP" && valid_lookup(call),
        "feature" => {
            let mut contract = serde_json::json!({});
            if policy.0.catalog_revision.is_some() {
                policy
                    .0
                    .bind_query_args(&call.id, &call.binding, &mut contract);
            }
            args.as_object().is_some_and(|o| {
                o.len() == crate::observation::query_arity(o) + codel_lang::pairs(&contract).count()
            }) && codel_lang::pairs(&contract).all(|(k, v)| args.get(k) == Some(v))
                && matches!(d["type"].as_str(), Some("AGGREGATION" | "TEMPORAL"))
                && valid_query(policy, call)
        }
        "model" => args.as_object().is_some_and(|params| {
            params.values().all(scalar)
                && policy.0.external_calls().any(|(s, _)| {
                    s["model"] == call.id
                        && params.len() == codel_lang::pairs(&s["params"]).count()
                        && params.keys().all(|k| s["params"].get(k).is_some())
                })
        }),
        "list" => match text(&policy.runtime_declaration(call).unwrap_or(d)["match_type"]) {
            "REGEX" | "PREFIX" => args.is_string(),
            _ => {
                scalar(args)
                    && policy
                        .0
                        .types
                        .lists
                        .get(&call.id)
                        .is_none_or(|ty| matches_type(args, ty))
            }
        },
        "service" => args["operation"].as_str().is_some_and(|op| {
            d["operations"][op]["parallel"] == true
                && args["params"].is_object()
                && args.as_object().is_some_and(|o| o.len() == 2)
        }),
        _ => false,
    }
}

pub(super) fn valid_model(d: &Value, v: &Value) -> bool {
    v.as_object()
        .is_some_and(|obj| !obj.is_empty() && obj.values().all(scalar))
        && codel_lang::pairs(&d["fields"])
            .all(|(k, t)| codel_lang::matches_type(&v[k], codel_lang::text(t)))
}

pub(super) fn valid_reply(policy: &Policy, call: &Call, observation: &Observation) -> bool {
    let d = policy
        .runtime_declaration(call)
        .unwrap_or(&call.declaration);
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
        "service" => match v["status"].as_u64() {
            Some(200..=299) => {
                let operation = text(&call.args["operation"]);
                let fields = policy
                    .0
                    .types
                    .responses
                    .get(&(call.id.clone(), operation.to_owned()));
                v["body"].is_object()
                    && fields.is_none_or(|fields| {
                        fields
                            .iter()
                            .all(|(name, ty)| matches_type(&v["body"][name], ty))
                    })
            }
            Some(100..=599) => true,
            _ => false,
        },
        "model" => valid_model(d, v),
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
        "graph" => Some("relation"),
        _ => None,
    }
}

pub(super) fn ambiguous_projection<'a>(plan: Plan<'a>, call: &Call) -> bool {
    if call.kind == "graph" && call.declaration.get("relation").is_none() {
        let traversal = |policy: &'a Policy| {
            let d = policy.0.get("graph", &call.id).ok()?;
            Some((d.get("relation")?, d.get("target")?))
        };
        return matches!((traversal(plan.baseline), traversal(plan.candidate)), (Some(a), Some(b)) if a != b);
    }
    let Some(field) = projection_field(call) else {
        return false;
    };
    if call.declaration.get(field).is_some() {
        return false;
    }
    let projection = |policy: &'a Policy| {
        let d = policy
            .runtime_declaration(call)
            .or_else(|| policy.0.get(&call.kind, &call.id).ok())?;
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
            Source::Sample => false,
            Source::Mock => allow_mock && self.available_at.is_none(),
        };
        if !permitted
            || self.source_id.trim().is_empty()
            || call.as_of != as_of
            || !eligible(candidate, &call)
            || !valid_reply(candidate, &call, &self.observation)
        {
            return Err(err("E_DATASET", "invalid supplemental observation").stage("validate"));
        }
        Ok(())
    }

    pub(super) fn classification(
        &self,
        base: &Policy,
        candidate: &Policy,
        record: &Record,
    ) -> &'static str {
        let call = &self.observation.call;
        let Ok(decl) = base.0.get(resource_kind(call), &call.id) else {
            return "added";
        };
        // Graph hops belong to the step and enter the call at execution time.
        let same = if call.kind == "graph" {
            eligible(base, call)
        } else {
            base.runtime_declaration(call).unwrap_or(decl)
                == candidate
                    .runtime_declaration(call)
                    .unwrap_or(&call.declaration)
                && (call.kind != "feature"
                    || (base.0.source_timestamps.get(&call.binding)
                        == candidate.0.source_timestamps.get(&call.binding)
                        && base.0.feature_inputs.get(&call.id)
                            == candidate.0.feature_inputs.get(&call.id)))
        };
        if !same
            || record
                .observations
                .iter()
                .any(|o| o.call.kind == call.kind && o.call.id == call.id && o.call != *call)
        {
            "substitution"
        } else {
            "newly_reached"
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
    let wire = record;
    let resolved = plan.baseline.resolved_record(wire);
    let record = resolved.as_ref();
    codel_engine::replay_traced(&plan.baseline.0, record, || false)?;
    let mut extra = Vec::new();
    if super::same_policy(plan.baseline, plan.candidate, record) {
        return Ok(extra);
    }
    let tape = plan
        .baseline
        .comparison_record(plan.candidate, wire, resolved);
    let record = tape.as_ref();
    let mut cursor = super::tape::Cursor::default();
    let mut gap = false;
    let outcome = codel_engine::evaluate_tape(&plan.candidate.0, record, [], false, |calls| {
        for call in calls {
            if record.observations.iter().any(|o| o.call == *call) {
                continue;
            }
            let frozen = plan.candidate.frozen_call(call);
            let reply = if eligible(plan.candidate, call) {
                resolve(&frozen)?
            } else {
                None
            };
            let Some(reply) = reply else {
                // Retain earlier frozen replies so comparison can identify
                // the actual gap. The group consumes no indices on failure.
                gap = true;
                return Err(err("E_INCOMPARABLE", "unavailable read"));
            };
            let mut item = Supplement {
                source: reply.source,
                source_id: reply.source_id,
                available_at: reply.available_at,
                observation: Observation {
                    call: frozen,
                    response: reply.response,
                },
            };
            item.validate_for_plan(plan, record.as_of, allow_mock)?;
            // The preparation cursor matches the engine's raw calls.
            if item.observation.call != *call {
                item.observation.call.clone_from(call);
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
    for item in &mut extra {
        plan.candidate
            .project_frozen_call(&mut item.observation.call);
    }
    Ok(extra)
}
