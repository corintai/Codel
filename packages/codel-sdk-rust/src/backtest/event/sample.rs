//! One user-supplied response per resource per sample. These are scenario
//! inputs, never evidence that a provider returned a value at a past time.
use super::{CheckedRow, EventObservation, EventPlan, EventRow, Matching, Source};
use crate::{
    backtest::{supplement, Diagnostic},
    Call, Observation, Policy, Result, Value,
};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Sample {
    replies: BTreeMap<String, Value>,
    pub(super) candidate_facts: Option<Value>,
    bound: BTreeMap<String, usize>,
    pub(super) observations: Vec<EventObservation>,
}

impl CheckedRow<EventRow> {
    /// Attach simulated responses by logical resource (e.g. "list.blocked").
    /// A sample cannot mix unbound values and recorded observations.
    pub fn with_sample_responses(mut self, replies: BTreeMap<String, Value>) -> Result<Self> {
        if !self.row.observations.is_empty() {
            return Err(super::evidence::invalid());
        }
        self.sample = Some(Box::new(Sample {
            replies,
            ..Sample::default()
        }));
        Ok(self)
    }

    /// A newly declared CSV field may decode differently for the candidate.
    /// Keep baseline paths and numeric checks tied to the original bytes.
    pub fn with_candidate_sample_facts(
        mut self,
        facts: &serde_json::value::RawValue,
        policy: &Policy,
    ) -> Result<Self> {
        let sample = self.sample.as_mut().ok_or_else(super::evidence::invalid)?;
        let value =
            codel_lang::request::event_value(facts).map_err(|_| super::evidence::invalid())?;
        if !value.is_object() {
            return Err(super::evidence::invalid());
        }
        self.candidate_invalid = policy
            .check_request_numbers(facts.get().as_bytes(), &[])
            .is_err();
        sample.candidate_facts = Some(value);
        Ok(self)
    }
}

impl EventPlan<'_> {
    /// Check the header even when a response column is entirely empty.
    pub fn accepts_sample_column(&self, kind: &str, id: &str, path: &[String]) -> bool {
        let mut untyped = false;
        let mut typed = false;
        for p in self.policies() {
            let Ok(d) = p.0.get(kind, id) else { continue };
            match kind {
                "feature"
                    if matches!(
                        d["type"].as_str(),
                        Some("LOOKUP" | "TEMPORAL" | "AGGREGATION")
                    ) =>
                {
                    return true
                }
                "model" | "service" => {
                    let mut constrained = kind == "model" && d["fields"].is_object();
                    if constrained && path.len() == 1 && d["fields"].get(&path[0]).is_some() {
                        return true;
                    }
                    for fields in contracts(p, kind, id) {
                        constrained = true;
                        if path.len() == 1 && fields.contains_key(&path[0]) {
                            return true;
                        }
                    }
                    typed |= constrained;
                    untyped |= !constrained;
                }
                "list" | "graph" => return true,
                _ => {}
            }
        }
        // Adding a Catalog to an unchanged call still checks the entire header.
        // A different operation may legitimately use an untyped column.
        untyped
            && (!typed
                || self
                    .baseline
                    .is_some_and(|p| changed_signature(p, self.candidate, kind, id)))
    }

    /// Validate both contracts, including skipped calls. A different operation
    /// or declaration can use the column only if it accepts the supplied value.
    pub fn validate_sample_response(&self, key: &str, value: &Value) -> Result<()> {
        let (kind, id) = key.split_once('.').ok_or_else(super::evidence::invalid)?;
        let mut valid = false;
        let mut rejected = false;
        for policy in self.policies() {
            if let Some(d) = declaration(policy, kind, id) {
                let ok = valid_response(policy, kind, id, d, value);
                valid |= ok;
                rejected |= !ok;
            }
        }
        if valid
            && (!rejected
                || self
                    .baseline
                    .is_some_and(|p| changed_signature(p, self.candidate, kind, id)))
        {
            return Ok(());
        }
        let mut e = super::evidence::invalid();
        // Pass only the subfield to the adapter for mapping to a column number.
        if kind == "service" || kind == "model" {
            for (name, v) in codel_lang::pairs(value) {
                let mut types = self
                    .policies()
                    .flat_map(|p| contracts(p, kind, id))
                    .filter_map(|fields| fields.get(name))
                    .peekable();
                if types.peek().is_some() && !types.any(|ty| codel_lang::matches_type(v, ty)) {
                    e.field.clone_from(name);
                    break;
                }
            }
        }
        Err(e)
    }
}

fn declaration<'a>(policy: &'a Policy, kind: &str, id: &str) -> Option<&'a Value> {
    policy
        .0
        .runtime_declarations
        .get(kind)
        .and_then(|defs| defs.get(id))
        .or_else(|| policy.0.resources.get(kind)?.get(id))
}

fn source<'a>(policy: &'a Policy, kind: &str, id: &str) -> Option<&'a Value> {
    #[cfg(feature = "runtime")]
    if let Some(raw) = &policy.1 {
        return raw.resources.get(kind)?.get(id);
    }
    policy.0.resources.get(kind)?.get(id)
}

fn changed_signature(base: &Policy, candidate: &Policy, kind: &str, id: &str) -> bool {
    if source(base, kind, id) != source(candidate, kind, id) {
        return true;
    }
    // Compare just this resource's pinned contracts. An unrelated Catalog
    // revision or a single projection must not relax preflight validation.
    if base.0.catalog_revision.is_none() || candidate.0.catalog_revision.is_none() {
        return false;
    }
    match kind {
        "service" | "model" => {
            let a = &base.0.types;
            let b = &candidate.0.types;
            operation_types(&a.responses, kind, id).ne(operation_types(&b.responses, kind, id))
                || operation_types(&a.params, kind, id).ne(operation_types(&b.params, kind, id))
        }
        "feature" => {
            fn timestamp<'a>(policy: &'a Policy, id: &str) -> Option<&'a String> {
                let query = policy.0.queries.get(id)?;
                policy.0.source_timestamps.get(&query.entity)
            }
            base.0.feature_inputs.get(id) != candidate.0.feature_inputs.get(id)
                || base.0.row_types.get(id) != candidate.0.row_types.get(id)
                || timestamp(base, id) != timestamp(candidate, id)
        }
        _ => false,
    }
}

fn operation_types<'a>(
    types: &'a codel_lang::OperationTypes,
    kind: &'a str,
    id: &'a str,
) -> impl Iterator<Item = (&'a (String, String), &'a codel_lang::FieldTypes)> {
    types
        .iter()
        .filter(move |((name, op), _)| name == id && op.is_empty() == (kind == "model"))
}

fn contracts<'a>(
    policy: &'a Policy,
    kind: &'a str,
    id: &'a str,
) -> impl Iterator<Item = &'a codel_lang::FieldTypes> {
    operation_types(&policy.0.types.responses, kind, id).map(|(_, fields)| fields)
}

fn valid_response(policy: &Policy, kind: &str, id: &str, d: &Value, value: &Value) -> bool {
    let input = policy.0.feature_inputs.get(id).map(String::as_str);
    match kind {
        "list" => value.is_boolean(),
        "graph" => {
            let count = |v: &Value| v.as_u64().is_some_and(|n| n <= codel_lang::MAX_INT as u64);
            count(value)
                || value.as_object().is_some_and(|obj| {
                    obj.keys()
                        .all(|k| matches!(k.as_str(), "count" | "complete"))
                        && obj.get("complete").is_none_or(Value::is_boolean)
                        && obj.get("count").map_or(value["complete"] == false, count)
                })
        }
        "service" | "model" => {
            if !value.is_object() || kind == "model" && !supplement::valid_model(d, value) {
                return false;
            }
            let complete = |fields: &codel_lang::FieldTypes| {
                fields
                    .iter()
                    .all(|(name, ty)| codel_lang::matches_type(&value[name], ty))
            };
            // A valid operation cannot mask bad or incomplete fields of a
            // second operation. Unbound Services have no declared field types.
            let mut schemas = contracts(policy, kind, id).peekable();
            schemas.peek().is_none()
                || codel_lang::pairs(value).all(|(name, _)| {
                    contracts(policy, kind, id)
                        .any(|fields| fields.contains_key(name) && complete(fields))
                })
        }
        "feature" if d["type"] == "LOOKUP" => {
            value.is_null()
                || supplement::scalar(value)
                    && input.is_none_or(|ty| codel_lang::matches_type(value, ty))
        }
        "feature" => {
            let Some(query) = policy.0.queries.get(id) else {
                return false;
            };
            if let Some(timestamp) = policy.0.source_timestamps.get(&query.entity) {
                if value.get("timestamp").is_some_and(|v| v != timestamp) {
                    return false;
                }
            }
            if value
                .get("input_type")
                .is_some_and(|v| input.is_some_and(|ty| v != ty))
            {
                return false;
            }
            if d["type"] == "AGGREGATION"
                && (!value.is_object() || value.get("aggregate").is_some())
            {
                let method = codel_lang::text(&d["method"]);
                let wrapped;
                let reply = if value.is_object() {
                    value
                } else {
                    wrapped = json!({"aggregate":method,"value":value});
                    &wrapped
                };
                return codel_engine::typed_aggregate_response(method, reply, input).is_ok();
            }
            codel_engine::feature_rows(value).is_ok_and(|(_, rows)| {
                rows.iter().all(|row| {
                    row.is_object()
                        && policy.0.row_types.get(id).is_none_or(|types| {
                            types.iter().all(|(name, ty)| {
                                row[name].is_null() || codel_lang::matches_type(&row[name], ty)
                            })
                        })
                        && query.field.as_ref().zip(input).is_none_or(|(field, ty)| {
                            row[field].is_null() || codel_lang::matches_type(&row[field], ty)
                        })
                })
            })
        }
        _ => false,
    }
}

// CSV supplies a scenario value, not a historical wire call. Complete only
// metadata inferred from the same source declaration on the other side.
// Never strip or overwrite a pinned contract, operation or business argument.
fn sample_call(plan: &EventPlan<'_>, policy: &Policy, call: &Call) -> Call {
    let mut key = policy.frozen_call(call);
    // The compiler groups all operations under one Service. A CSV value
    // belongs to the invoked operation, including its own parallel flag.
    if call.kind == "service" {
        if let Some(ops) = key.declaration["operations"].as_object_mut() {
            ops.retain(|op, _| op == codel_lang::text(&call.args["operation"]));
        }
    }
    if policy.0.catalog_revision.is_some() || plan.baseline.is_none() {
        return key;
    }
    for other in plan.policies() {
        if other.0.catalog_revision.is_none() {
            continue;
        }
        if call.kind == "feature"
            && source(other, "feature", &call.id) == Some(&key.declaration)
            && key.args.get("timestamp").is_none()
            && key.args.get("input_type").is_none()
        {
            other
                .0
                .bind_query_args(&call.id, &call.binding, &mut key.args);
        }
        if matches!(call.kind.as_str(), "model" | "list")
            && source(other, &call.kind, &call.id) == Some(&key.declaration)
        {
            if let Ok(bound) = other.0.get(&call.kind, &call.id) {
                key.declaration.clone_from(bound);
            }
        }
        if call.kind == "graph"
            && key.declaration.get("relation").is_none()
            && key.declaration.get("target").is_none()
        {
            let mut raw = key.declaration.clone();
            let hops = raw.as_object_mut().and_then(|d| d.remove("hops"));
            if source(other, "graph", &call.id) == Some(&raw) {
                if let Ok(bound) = other.0.get("graph", &call.id) {
                    if bound.get("relation").is_some() {
                        key.declaration.clone_from(bound);
                        if let Some(hops) = hops {
                            key.declaration["hops"] = hops;
                        }
                    }
                }
            }
        }
    }
    key
}

fn accepts_call(policy: &Policy, call: &Call, kind: &str, value: &Value) -> bool {
    if kind == "service" {
        let operation = codel_lang::text(&call.args["operation"]);
        return policy
            .0
            .types
            .responses
            .get(&(call.id.clone(), operation.into()))
            .is_none_or(|fields| {
                fields
                    .iter()
                    .all(|(name, ty)| codel_lang::matches_type(&value[name], ty))
            });
    }
    declaration(policy, kind, &call.id)
        .is_some_and(|d| valid_response(policy, kind, &call.id, d, value))
}

fn response(call: &Call, value: &Value) -> Value {
    match call.kind.as_str() {
        "lookup" if value.is_null() => json!({"found":false}),
        "lookup" => json!({"found":true,"value":value}),
        "feature" if !value.is_object() || value.get("aggregate").is_some() => {
            let mut value = if value.is_object() {
                value.clone()
            } else {
                json!({"aggregate":call.declaration["method"],"value":value})
            };
            // Use the response owner's metadata, never an inferred peer type
            // that would retroactively change an archived unbound decision.
            for name in ["timestamp", "input_type"] {
                if let Some(field) = call.args.get(name) {
                    if value.get(name).is_none() {
                        value[name] = field.clone();
                    }
                }
            }
            value
        }
        "service" => json!({"status":200,"body":value}),
        "graph" if value.is_number() => json!({"complete":true,"count":value}),
        "graph" if value.get("count").is_some() && value.get("complete").is_none() => {
            let mut graph = value.clone();
            graph["complete"] = Value::Bool(true);
            graph
        }
        _ => value.clone(),
    }
}

impl Sample {
    pub(super) fn resolve(
        &mut self,
        plan: &EventPlan<'_>,
        policy: &Policy,
        calls: &[Call],
        used: &mut Vec<usize>,
    ) -> std::result::Result<Vec<Result<Value>>, Box<Diagnostic>> {
        let mut pending = Vec::with_capacity(calls.len());
        for call in calls {
            let kind = match call.kind.as_str() {
                "lookup" => "feature",
                "feature" | "list" | "graph" | "model" | "service" => &call.kind,
                _ => return Err(Box::new(Diagnostic::missing(call, vec![]))),
            };
            let key = format!("{kind}.{}", call.id);
            // Some contracts (notably Service and Lookup result types) are
            // absent from the call key. Check the original cell on both sides
            // before binding it, even when an earlier side already used it.
            let Some(value) = self
                .replies
                .get(&key)
                .filter(|v| accepts_call(policy, call, kind, v))
            else {
                return Err(Box::new(Diagnostic::missing(call, vec![])));
            };
            let frozen = sample_call(plan, policy, call);
            // Bind on first use, including calls in incomplete parallel groups.
            // A changed key, operation, deployment or declaration cannot borrow
            // the baseline response. Each side may consume it at most once.
            let i = if let Some(&i) = self.bound.get(&key) {
                if self.observations[i].observation.call != frozen
                    || used.contains(&i)
                    || pending.contains(&i)
                {
                    return Err(Box::new(Diagnostic::missing(call, vec![])));
                }
                i
            } else {
                let i = self.observations.len();
                self.bound.insert(key.clone(), i);
                self.observations.push(EventObservation {
                    source: Source::Sample,
                    source_id: key,
                    available_at: None,
                    matching: Matching::Snapshot,
                    observation: Observation {
                        call: frozen,
                        response: Ok(response(call, value)),
                    },
                });
                i
            };
            pending.push(i);
        }
        let replies = pending
            .iter()
            .map(|&i| self.observations[i].observation.response.clone())
            .collect();
        used.extend(pending);
        Ok(replies)
    }
}
