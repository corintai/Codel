//! Bounded, offline verification. No runtime or provider handle is accepted.
use crate::{
    err, fixtures::key as call_id, same_value, Fixtures, Policy, Record, Result, Unbound, Value,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
fn invalid(message: impl Into<String>) -> crate::Error {
    err("E_FIXTURE", message).stage("verify")
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    schema_version: u32,
    as_of: i64,
    facts: BTreeMap<String, Value>,
    #[serde(default)]
    domains: BTreeMap<String, Domain>,
    assertions: Vec<Assertion>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Domain {
    Values(Vec<Value>),
    Boundary { boundary: i64 },
}
// Bind a synthetic reply to the actual request. The fixture and live
// providers may use different representations of the source declaration.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceCall {
    kind: String,
    id: String,
    binding: String,
    args: Value,
}

impl ResourceCall {
    fn matches_args(&self, policy: &Policy, actual: &Value) -> bool {
        if same_value(&self.args, actual) {
            return true;
        }
        // A live aggregate can omit the query contract added by the offline
        // Catalog. Resolve only those metadata fields, never the query values.
        if self.kind == "feature"
            && self.args.is_object()
            && self.args.get("timestamp").is_none()
            && self.args.get("input_type").is_none()
        {
            let mut bound = self.args.clone();
            policy
                .0
                .bind_query_args(&self.id, &self.binding, &mut bound);
            return same_value(&bound, actual);
        }
        false
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Assertion {
    id: String,
    #[serde(default)]
    unchanged: bool,
    #[serde(default)]
    no_new_calls: bool,
    when: Option<Value>,
    outcome: Option<String>,
    #[serde(default)]
    forbidden_outcomes: Vec<String>,
    #[serde(default)]
    forbidden_actions: Vec<String>,
    #[serde(default)]
    required_actions: Vec<String>,
    exact_decision: Option<Value>,
    rule_events: Option<Vec<Value>>,
    resource_calls: Option<Vec<ResourceCall>>,
    #[serde(default)]
    forbidden_calls: Vec<String>,
    calls: Option<Vec<String>>,
    allow_state_writes: Option<bool>,
    set: Option<BTreeMap<String, Value>>,
}

/// Counterexample search and finite verification share assertion semantics.
pub(crate) fn prepare_constraint(
    policy: &Policy,
    raw: &Value,
) -> Result<(Option<Policy>, Assertion)> {
    let mut input = raw.clone();
    if let Some(map) = input.as_object_mut() {
        map.entry("id").or_insert_with(|| json!("assertion"));
        if map.get("when") == Some(&Value::Null) {
            return Err(invalid("expected a condition instead of null"));
        }
    }
    let a: Assertion = serde_json::from_value(input).map_err(|_| invalid("invalid assertion"))?;
    a.validate(&[policy])?;
    if a.compares() {
        return Err(invalid(
            "comparison assertions require verify with a candidate",
        ));
    }
    let compiled = a
        .when
        .as_ref()
        .map(|w| guard(w, &policy.input_contract().to_string()))
        .transpose()?;
    Ok((compiled, a))
}

fn guard(when: &Value, contract: &str) -> crate::Result<Policy> {
    let doc = json!({"codel":crate::capabilities()["language"]["latest_supported"],"registry":[{"when":"true","pipeline":"guard"}],
        "pipeline":{"id":"guard","decision":[{"when":when,"results":{"outcome":"APPROVE"}},
        {"default":true,"results":{"outcome":"DECLINE"}}]}})
    .to_string();
    Policy::compile(&["guard.yaml"], contract, |_| Ok(doc.clone()))
}
// Check the compiled resource table, including implicit resources from
// Pipeline steps. An asset name may itself contain dots.
fn declares_call(p: &Policy, call: &str) -> bool {
    if call == "commit" {
        return true;
    }
    let Some((kind, id)) = call.split_once('.') else {
        return false;
    };
    match kind {
        "service" => id.rsplit_once('.').is_some_and(|(asset, operation)| {
            p.definition(kind, asset)
                .is_some_and(|d| d["operations"].get(operation).is_some())
        }),
        "feature" | "lookup" => p.definition("feature", id).is_some_and(|d| {
            matches!(
                (kind, codel_lang::text(&d["type"])),
                ("lookup", "LOOKUP") | ("feature", "AGGREGATION" | "TEMPORAL")
            )
        }),
        "list" | "state" | "model" | "graph" => p.definition(kind, id).is_some(),
        _ => false,
    }
}
impl Assertion {
    fn compares(&self) -> bool {
        self.unchanged || self.no_new_calls
    }

    fn validate(&self, policies: &[&Policy]) -> Result<()> {
        if self
            .when
            .as_ref()
            .is_some_and(|v| !v.is_string() && !v.is_object())
        {
            return Err(invalid(format!(
                "expected condition in assertion {}",
                self.id
            )));
        }
        for id in self.required_actions.iter().chain(&self.forbidden_actions) {
            if !policies
                .iter()
                .any(|p| p.definition("action", id).is_some())
            {
                return Err(invalid(format!(
                    "unknown action {id} in assertion {}",
                    self.id
                )));
            }
        }
        for call in self
            .forbidden_calls
            .iter()
            .chain(self.calls.iter().flatten())
        {
            if !policies.iter().any(|p| declares_call(p, call)) {
                return Err(invalid(format!(
                    "unknown call {call} in assertion {}",
                    self.id
                )));
            }
        }
        if self
            .exact_decision
            .as_ref()
            .is_some_and(|d| !d["outcome"].is_string())
        {
            return Err(invalid("exact_decision requires an outcome"));
        }
        if self.id.trim().is_empty()
            || !self.compares()
                && self.exact_decision.is_none()
                && self.rule_events.is_none()
                && self.resource_calls.is_none()
                && self.outcome.is_none()
                && self.forbidden_outcomes.is_empty()
                && self.forbidden_actions.is_empty()
                && self.required_actions.is_empty()
                && self.forbidden_calls.is_empty()
                && self.calls.is_none()
                && self.allow_state_writes != Some(false)
                && self.set.as_ref().is_none_or(BTreeMap::is_empty)
        {
            return Err(invalid("empty assertion"));
        }
        if self
            .outcome
            .iter()
            .chain(&self.forbidden_outcomes)
            .any(|v| {
                !matches!(
                    v.as_str(),
                    "APPROVE" | "DECLINE" | "PASS" | "REVIEW" | "HOLD"
                )
            })
        {
            return Err(invalid("unknown outcome"));
        }
        Ok(())
    }
    pub(crate) fn failure(
        &self,
        policy: &Policy,
        out: &Value,
        record: &Record,
    ) -> Option<&'static str> {
        if self.outcome.as_ref().is_some_and(|v| out["outcome"] != *v)
            || self.forbidden_outcomes.iter().any(|v| out["outcome"] == *v)
        {
            return Some("outcome");
        }
        if self
            .exact_decision
            .as_ref()
            .is_some_and(|d| !same_value(out, d))
        {
            return Some("exact_decision");
        }
        if let Some(expected) = &self.resource_calls {
            if expected.len() != record.observations.len()
                || expected
                    .iter()
                    .zip(&record.observations)
                    .any(|(wanted, observed)| {
                        let call = &observed.call;
                        call.kind != wanted.kind
                            || call.id != wanted.id
                            || call.binding != wanted.binding
                            || !wanted.matches_args(policy, &call.args)
                    })
            {
                return Some("resource_calls");
            }
        }
        if let Some(expected) = &self.rule_events {
            let mut actual = record
                .trace
                .iter()
                .filter(|e| matches!(e["event"].as_str(), Some("rule" | "score" | "veto")));
            if expected
                .iter()
                .any(|e| actual.next().is_none_or(|v| !same_value(v, e)))
                || actual.next().is_some()
            {
                return Some("rule_events");
            }
        }
        let has = |id: &String| {
            codel_lang::items(&out["actions"])
                .iter()
                .any(|a| a["action"] == *id)
        };
        if self.forbidden_actions.iter().any(has) || !self.required_actions.iter().all(has) {
            return Some("actions");
        }
        let calls: Vec<_> = record
            .observations
            .iter()
            .map(|o| call_id(&o.call))
            .collect();
        if self
            .calls
            .as_ref()
            .is_some_and(|expected| expected != &calls)
            || calls.iter().any(|x| self.forbidden_calls.contains(x))
        {
            return Some("calls");
        }
        if self.allow_state_writes == Some(false) && calls.iter().any(|x| x == "commit") {
            return Some("state");
        }
        if self.set.as_ref().is_some_and(|m| {
            m.iter()
                .any(|(key, val)| out["set"].get(key).is_none_or(|v| !same_value(v, val)))
        }) {
            return Some("set");
        }
        None
    }
}

#[derive(Default)]
struct Counts {
    hit: BTreeMap<String, usize>,
    calls: BTreeMap<String, usize>,
    errors: Vec<Value>,
    witnesses: Vec<Value>,
    missing: usize,
    incomplete_comparison: bool,
    violations: usize,
    changed: usize,
    comparable: usize,
}
fn call_counts(rec: &Record) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for obs in &rec.observations {
        *counts.entry(call_id(&obs.call)).or_default() += 1;
    }
    counts
}
impl Policy {
    /// Evaluate a v1 finite-domain suite over this policy and already pinned candidates.
    /// Read the report's passed flag. Malformed suites produce an error, while violations
    /// and missing evidence return a non-passing report for inspection.
    pub fn verify_domain(
        &self,
        candidates: &[Policy],
        bytes: &[u8],
        fixture_bytes: Option<&[u8]>,
    ) -> Result<Value> {
        let suite: Suite = codel_lang::strict_json_rows(bytes, "assertions")
            .map_err(|e| invalid(e.to_string()))?;
        if suite.schema_version != 1 || suite.assertions.is_empty() || candidates.len() > 32 {
            return Err(invalid(
                "require v1, nonempty assertions and at most 32 candidates",
            ));
        }
        let contract = self.input_contract().to_string();
        let policies: Vec<_> = std::iter::once(self).chain(candidates).collect();
        for policy in &policies {
            policy.check_request_numbers(bytes, &["facts"])?;
            policy.check_domains(bytes)?;
        }
        let mut seen = BTreeSet::new();
        let mut guards = Vec::new();
        for a in &suite.assertions {
            a.validate(&policies)?;
            if !seen.insert(&a.id) {
                return Err(invalid("duplicate assertion ID"));
            }
            if candidates.is_empty() && a.compares() {
                return Err(invalid("comparison requires a candidate"));
            }
            guards.push(a.when.as_ref().map(|w| guard(w, &contract)).transpose()?);
        }
        let mut size = 1;
        let mut domains = vec![];
        for (k, domain) in suite.domains {
            let values = match domain {
                Domain::Values(v) => v,
                Domain::Boundary { boundary: n }
                    if n.unsigned_abs() < codel_lang::MAX_INT as u64 =>
                {
                    vec![json!(n - 1), json!(n), json!(n + 1)]
                }
                _ => return Err(invalid("boundary exceeds exact INTEGER range")),
            };
            if values.is_empty() || values.len() > 10000 / size {
                return Err(invalid("require 1 to 10000 combinations"));
            }
            size *= values.len();
            domains.push((k, values));
        }

        let fixture = fixture_bytes.map(Fixtures::parse).transpose()?;
        let mut stats: Vec<_> = policies
            .iter()
            .map(|_| Counts {
                hit: suite.assertions.iter().map(|a| (a.id.clone(), 0)).collect(),
                ..Counts::default()
            })
            .collect();
        for index in 0..size {
            let mut facts = json!(suite.facts);
            let mut pos = index;
            let mut variation = json!({});
            for (k, v) in &domains {
                facts[k] = v[pos % v.len()].clone();
                variation[k] = facts[k].clone();
                pos /= v.len();
            }
            let evaluate = |p: &Policy| match &fixture {
                Some(f) => f.record(p, facts.clone(), Some(suite.as_of), None),
                None => Ok(p.record(facts.clone(), suite.as_of, &Unbound)),
            };
            let baseline = evaluate(self);
            let old = baseline.as_ref().ok().filter(|r| r.result.is_ok());
            let old_calls = old.map(call_counts).unwrap_or_default();
            let mut applies = None;
            for (i, (p, s)) in policies.iter().zip(&mut stats).enumerate() {
                let candidate;
                let result = if i == 0 {
                    &baseline
                } else {
                    candidate = evaluate(p);
                    &candidate
                };
                let checked = result
                    .as_ref()
                    .and_then(|r| r.result.as_ref().map(|out| (r, out)));
                let (record, out) = match checked {
                    Ok(v) => v,
                    Err(e) => {
                        s.missing += 1;
                        if s.errors.len() < 16 {
                            s.errors.push(json!({"index":index,"code":e.code}));
                        }
                        continue;
                    }
                };
                let calls = call_counts(record);
                for (k, n) in &calls {
                    *s.calls.entry(k.clone()).or_default() += n;
                }
                s.comparable += usize::from(old.is_some());
                let changed = i > 0
                    && old.is_some_and(|old| {
                        old.result != record.result
                            || !self.changed_effects(p, old, record).is_empty()
                    });
                if changed {
                    s.changed += 1;
                }
                let added = old.is_some()
                    && calls
                        .iter()
                        .any(|(key, count)| *count > old_calls.get(key).copied().unwrap_or(0));
                if applies.is_none() {
                    let mut active = Vec::new();
                    for (a, g) in suite.assertions.iter().zip(&guards) {
                        if let Some(g) = g {
                            if g.execute(facts.clone(), suite.as_of, &Unbound)?["outcome"]
                                != "APPROVE"
                            {
                                continue;
                            }
                        }
                        active.push(a);
                    }
                    applies = Some(active);
                }
                for a in applies.iter().flatten() {
                    // A baseline gap blocks comparison, but independent checks
                    // on this candidate can still yield a counterexample.
                    if a.compares() && old.is_none() {
                        s.incomplete_comparison = true;
                    } else {
                        *s.hit.get_mut(&a.id).expect("registered assertion") += 1;
                    }
                    let failure = if a.unchanged && changed {
                        Some("changed")
                    } else if a.no_new_calls && added {
                        Some("new_calls")
                    } else {
                        a.failure(p, out, record)
                    };
                    if let Some(field) = failure {
                        s.violations += 1;
                        if s.witnesses.len() < 16 {
                            s.witnesses.push(json!({"assertion":a.id,"field":field,"index":index,"variation":variation}));
                        }
                    }
                }
            }
        }
        let mut passed = true;
        let mut reports = Vec::new();
        for (p, s) in policies.iter().zip(stats) {
            let status = if s.violations > 0 {
                "counterexample"
            } else if s.missing > 0 || s.incomplete_comparison || s.hit.values().any(|&n| n == 0) {
                "insufficient_evidence"
            } else {
                "passed_declared_domain"
            };
            passed &= status == "passed_declared_domain";
            reports.push(json!({"identity":p.identity(),"status":status,"coverage":s.hit,"violations":s.violations,
                "counterexamples":s.witnesses,"failed_requests":s.missing,"errors":s.errors,"comparable":s.comparable,
                "changed":s.changed,"calls":s.calls,"compatibility":self.compatibility(p)}));
        }
        use sha2::{Digest, Sha256};
        let digest = |b: &[u8]| format!("{:x}", Sha256::digest(b));
        Ok(
            json!({"schema_version":1,"mode":"offline","as_of":suite.as_of,"suite_sha256":digest(bytes),
            "fixture_sha256":fixture_bytes.map(digest),"passed":passed,"cases_per_policy":size,"reports":reports}),
        )
    }
}
