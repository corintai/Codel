use super::{EventObservation, EventPlan, EventRow, Matching, Source};
use crate::{
    backtest::{supplement, Plan},
    err, Call, Policy, Result, Value,
};
use codel_lang::{matches_type, text};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

pub(super) fn invalid() -> crate::Error {
    err("E_DATASET", "invalid event evidence").stage("validate")
}

fn state_key(policy: &Policy, declaration: &Value, key: &Value) -> bool {
    let mut field = &policy.0.input;
    let Some(path) = text(&declaration["key"]).strip_prefix("facts.") else {
        return false;
    };
    for name in path.split('.') {
        field = &field["fields"][name];
    }
    matches_type(key, text(&field["type"]))
}

fn state_value(decl: &Value, value: &Value) -> bool {
    decl["value_type"]
        .as_str()
        .map_or_else(|| supplement::scalar(value), |ty| matches_type(value, ty))
}

fn state_read(decl: &Value, reply: &Value) -> bool {
    match reply["found"].as_bool() {
        Some(true) => state_value(decl, &reply["value"]) && !reply["revision"].is_null(),
        Some(false) => true,
        None => false,
    }
}

fn valid_commit(policy: &Policy, call: &Call) -> bool {
    let Some(batch) = call.args.as_array() else {
        return false;
    };
    let mut seen = BTreeSet::new();
    call.binding.is_empty()
        && call.id.is_empty()
        && call.declaration.is_null()
        && !batch.is_empty()
        && batch.iter().all(|write| {
            let id = text(&write["id"]);
            let Ok(d) = policy.0.get("state", id) else {
                return false;
            };
            let d = policy.state_contract(id, d);
            seen.insert(id)
                && write.as_object().is_some_and(|o| o.len() == 5)
                && write["from"] == d["from"]
                && state_key(policy, d, &write["key"])
                && state_read(d, &write["baseline"])
                && state_value(d, &write["value"])
        })
}

fn valid_for(policy: &Policy, item: &EventObservation, call: &Call) -> bool {
    let observation = &item.observation;
    let ordered = item.matching == Matching::Ordered;
    let ok = observation.response.as_ref().ok();
    match call.kind.as_str() {
        "commit" => {
            ordered && valid_commit(policy, call) && ok.is_none_or(|v| v["committed"].is_boolean())
        }
        "state" => {
            ordered
                && call.declaration["from"] == call.binding
                && policy.0.get("state", &call.id).is_ok_and(|d| {
                    d == &call.declaration
                        && state_key(policy, d, &call.args)
                        && ok.is_none_or(|v| state_read(policy.state_contract(&call.id, d), v))
                })
        }
        "service" => {
            let Some(op) = call.args["operation"].as_str() else {
                return false;
            };
            let Ok(d) = policy.0.get("service", &call.id) else {
                return false;
            };
            let operation = &d["operations"][op];
            call.declaration["from"] == call.binding
                && d == &call.declaration
                && operation.is_object()
                && (ordered || operation["parallel"] == true)
                && call.args["params"].is_object()
                && call.args.as_object().is_some_and(|o| o.len() == 2)
                && supplement::valid_reply(policy, call, observation)
        }
        _ => {
            supplement::eligible(policy, call) && supplement::valid_reply(policy, call, observation)
        }
    }
}

impl EventObservation {
    pub(super) fn validate(
        &self,
        plan: &EventPlan<'_>,
        as_of: i64,
    ) -> Result<[Option<Cow<'_, Call>>; 2]> {
        let permitted = match self.source {
            Source::Historical => self.available_at.is_some_and(|t| t <= as_of),
            Source::Sample => false,
            Source::Mock => {
                plan.allow_mock && self.available_at.is_none() && self.matching == Matching::Ordered
            }
        };
        if !permitted
            || self.source_id.trim().is_empty()
            || self.observation.call.as_of != as_of
            || self
                .observation
                .response
                .as_ref()
                .is_err_and(|e| e.code.trim().is_empty())
        {
            return Err(invalid());
        }
        let candidate = plan.candidate;
        if plan.baseline.is_some_and(|baseline| {
            supplement::ambiguous_projection(
                Plan {
                    baseline,
                    candidate,
                },
                &self.observation.call,
            )
        }) {
            return Err(invalid());
        }
        // Each side can only consume observations valid for its own resources.
        // Two different runtime contracts can produce identical raw calls.
        let resolve = |policy: &Policy| {
            let call = policy.resolve_observation(&self.observation, false);
            valid_for(policy, self, &call).then_some(call)
        };
        let a = plan.baseline.and_then(resolve);
        let b = resolve(candidate);
        if a.is_none() && b.is_none() {
            return Err(invalid());
        }
        Ok([a, b])
    }
}

pub(super) type Positions<'a> = HashMap<Cow<'a, Call>, Vec<usize>>;

impl EventRow {
    /// Validate all entries, including unreachable calls. Adapters enforce
    /// uniqueness of request IDs over the complete stream before execution.
    pub fn validate(&self, plan: &EventPlan<'_>) -> Result<()> {
        self.index(plan).map(drop)
    }

    pub(super) fn index(&self, plan: &EventPlan<'_>) -> Result<[Positions<'_>; 2]> {
        let mut indexes = [Positions::new(), Positions::new()];
        if self.id.trim().is_empty() || !self.facts.is_object() {
            return Err(invalid());
        }
        for (i, item) in self.observations.iter().enumerate() {
            let keys = item.validate(plan, self.as_of)?;
            for (index, key) in indexes.iter_mut().zip(keys) {
                let Some(key) = key else { continue };
                let positions = index.entry(key).or_default();
                if let Some(&first) = positions.first() {
                    if self.observations[first].matching != item.matching
                        || (item.matching == Matching::Snapshot
                            && item.observation.call.kind == "service")
                    {
                        return Err(invalid());
                    }
                }
                positions.push(i);
            }
        }
        Ok(indexes)
    }
}

fn group(call: &Call) -> (&str, &str, &str) {
    (
        &call.kind,
        &call.id,
        if call.kind == "service" {
            text(&call.args["operation"])
        } else {
            ""
        },
    )
}

// Cancel identical reads one-for-one, then check for residuals on both
// sides of a logical resource. A skip or a reorder alone is not a swap.
pub(super) fn substituted(items: &[EventObservation], left: &[usize], right: &[usize]) -> bool {
    let mut remaining = right
        .iter()
        .map(|&i| &items[i])
        .filter(|e| e.observation.call.kind != "commit")
        .collect::<Vec<_>>();
    let mut unmatched = BTreeSet::new();
    for &i in left {
        let item = &items[i];
        if let Some(pos) = remaining.iter().position(|other| {
            item.source == other.source
                && item.source_id == other.source_id
                && item.observation == other.observation
        }) {
            remaining.swap_remove(pos);
        } else {
            unmatched.insert(group(&item.observation.call));
        }
    }
    remaining
        .iter()
        .any(|e| unmatched.contains(&group(&e.observation.call)))
}
