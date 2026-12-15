//! Codel Engine. Per-request data, provider calls, transactions and replay.
use codel_lang::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
mod eval;
mod external;
pub use external::StaticList;
mod feature;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Call {
    pub kind: String,
    pub id: String,
    pub binding: String,
    pub declaration: V,
    pub args: V,
    pub as_of: i64,
}
/// Implement one scoped host binding. A commit must compare every observed revision
/// and apply all writes atomically. Provider values are data, never policy source.
pub trait Provider: Send + Sync {
    fn call(&self, call: &Call) -> Result<V>;
}
impl<F: Fn(&Call) -> Result<V> + Send + Sync> Provider for F {
    fn call(&self, c: &Call) -> Result<V> {
        self(c)
    }
}
pub struct Unbound;
impl Provider for Unbound {
    fn call(&self, c: &Call) -> Result<V> {
        Err(err(
            if c.kind == "list" {
                "E_LIST_UNAVAILABLE"
            } else {
                "E_BINDING"
            },
            format!("missing {} binding {}", c.kind, c.binding),
        ))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Observation {
    pub call: Call,
    pub response: Result<V>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExecutionLimits {
    pub max_evaluations: u64,
    pub max_provider_calls: u64,
}
impl Default for ExecutionLimits {
    fn default() -> Self {
        Self {
            max_evaluations: 1_000_000,
            max_provider_calls: 1024,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub limits: ExecutionLimits,
    pub revision: String,
    pub facts: V,
    pub as_of: i64,
    pub observations: Vec<Observation>,
    pub trace: Vec<V>,
    pub result: Result<V>,
}
struct Run<'a> {
    p: &'a Program,
    provider: &'a dyn Provider,
    record: Record,
    trace: bool,
    collect: bool,
    remaining: ExecutionLimits,
    vars: V,
    service: V,
    results: V,
    total: i32,
    stack: Vec<String>,
    cache: BTreeMap<String, V>,
    writes: BTreeMap<String, V>,
    baseline: BTreeMap<String, V>,
    formula: bool,
}
fn failure(msg: &str) -> Error {
    err("E_TYPE", msg)
}
fn provider_error(msg: &str) -> Error {
    err("E_PROVIDER", msg)
}
fn check_fields(fields: &V, data: &V) -> Result<()> {
    let bad = || err("E_INPUT_SCHEMA", "request does not satisfy input contract");
    if !data.is_object() || pairs(data).any(|(k, _)| fields.get(k).is_none()) {
        return Err(bad());
    }
    for (k, f) in pairs(fields) {
        let Some(v) = data.get(k) else {
            if f["required"] == true {
                return Err(bad().at("facts", k));
            }
            continue;
        };
        let ok = match text(&f["type"]) {
            "ARRAY" => v
                .as_array()
                .is_some_and(|a| a.iter().all(|x| matches_type(x, text(&f["items"])))),
            "OBJECT" => {
                check_fields(&f["fields"], v)?;
                true
            }
            t => matches_type(v, t),
        };
        if !ok {
            return Err(bad().at("facts", k));
        }
    }
    Ok(())
}
pub fn execute(p: &Program, provider: &dyn Provider, facts: V, as_of: i64, trace: bool) -> Record {
    execute_with(
        p,
        provider,
        facts,
        as_of,
        ExecutionLimits::default(),
        trace,
        trace,
    )
}
pub fn execute_with(
    p: &Program,
    provider: &dyn Provider,
    facts: V,
    as_of: i64,
    limits: ExecutionLimits,
    collect: bool,
    trace: bool,
) -> Record {
    let mut run = Run {
        collect,
        remaining: limits.clone(),
        p,
        provider,
        trace,
        vars: json!({}),
        results: json!({}),
        service: json!({}),
        total: 0,
        stack: vec![],
        cache: BTreeMap::new(),
        writes: BTreeMap::new(),
        baseline: BTreeMap::new(),
        formula: false,
        record: Record {
            limits,
            revision: p.revision.clone(),
            facts,
            as_of,
            observations: vec![],
            trace: vec![],
            result: Ok(V::Null),
        },
    };
    let result = run.decision().map_err(|mut e| {
        e.operation = "execute".into();
        e
    });
    if let Err(e) = &result {
        run.event("error", json!(e.code))
    }
    run.record.result = result;
    run.record
}
/// Replay through a closed, ordered tape. No live provider is accepted.
pub fn replay(p: &Program, rec: &Record) -> Result<Record> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mismatch = || {
        err(
            "E_REPLAY",
            "revision, inputs, observations or decision differ",
        )
        .stage("execute")
    };
    if p.revision != rec.revision {
        return Err(mismatch());
    }
    let cursor = AtomicUsize::new(0);
    let tape = |call: &Call| {
        let i = cursor.fetch_add(1, Ordering::Relaxed);
        let item = rec
            .observations
            .get(i)
            .filter(|v| v.call == *call)
            .ok_or_else(mismatch)?;
        item.response.clone()
    };
    let actual = execute_with(
        p,
        &tape,
        rec.facts.clone(),
        rec.as_of,
        rec.limits.clone(),
        true,
        !rec.trace.is_empty(),
    );
    if cursor.load(Ordering::Relaxed) != rec.observations.len() || actual != *rec {
        return Err(mismatch());
    }
    Ok(actual)
}
impl Run<'_> {
    fn event(&mut self, kind: &str, data: V) {
        if self.trace {
            self.record
                .trace
                .push(json!({"path":self.stack,"event":kind,"data":data}));
        }
    }
    fn call(&mut self, k: &str, id: &str, binding: &str, decl: &V, args: V) -> Result<V> {
        self.remaining.max_provider_calls = self
            .remaining
            .max_provider_calls
            .checked_sub(1)
            .ok_or_else(|| err("E_EXECUTION_LIMIT", "provider call limit"))?;
        let call = Call {
            kind: k.into(),
            id: id.into(),
            binding: binding.into(),
            declaration: decl.clone(),
            args,
            as_of: self.record.as_of,
        };
        let response = self.provider.call(&call);
        if self.collect {
            self.record.observations.push(Observation {
                call,
                response: response.clone(),
            })
        }
        response
    }
    fn decision(&mut self) -> Result<V> {
        check_fields(&self.p.input["fields"], &self.record.facts)?;
        let p = self.p;
        let row = self
            .choose(items(&p.registry))?
            .ok_or_else(|| err("E_NO_PIPELINE_MATCH", "no Registry route"))?;
        let result = self
            .pipeline(text(&row["pipeline"]))?
            .ok_or_else(|| err("E_PIPELINE_SKIPPED", "entry guard failed"))?;
        if !self.writes.is_empty() {
            let mut providers = BTreeSet::new();
            let mut batch = Vec::new();
            for (id, value) in &self.writes {
                let d = p.get("state", id)?;
                providers.insert(text(&d["provider"]));
                batch.push(json!({"id":id,"key":self.fact(text(&d["key"]))?,"baseline":self.baseline[id],"value":value}));
            }
            if providers.len() != 1 {
                return Err(err("E_STATE_COMMIT", "multiple State providers"));
            }
            let result = self.call(
                "commit",
                "",
                providers.first().unwrap(),
                &V::Null,
                json!(batch),
            );
            let result = result.and_then(|v| {
                if v["committed"] == true {
                    Ok(())
                } else {
                    Err(err("E_STATE_COMMIT", "provider did not confirm commit"))
                }
            });
            if self.trace {
                self.event("commit", json!(result.is_ok()));
            }
            result.map_err(|e| {
                if matches!(
                    e.code.as_str(),
                    "E_STATE_CONFLICT" | "E_REPLAY" | "E_EXECUTION_LIMIT"
                ) {
                    e
                } else {
                    err("E_STATE_COMMIT", e.message)
                }
            })?;
        }
        Ok(result)
    }
    fn when(&mut self, v: &V) -> Result<bool> {
        if v.is_null() {
            return Ok(true);
        }
        if let Some(s) = v.as_str() {
            return self
                .eval(&self.p.expressions[s])?
                .as_bool()
                .ok_or_else(|| failure("expected Boolean condition"));
        }
        let (k, xs) = pairs(v).next().ok_or_else(|| failure("condition"))?;
        for x in items(xs) {
            let hit = self.when(x)?;
            if k == "not" {
                return Ok(!hit);
            }
            if hit == (k == "any") {
                return Ok(hit);
            }
        }
        Ok(k == "all")
    }
    fn choose<'b>(&mut self, rows: &'b [V]) -> Result<Option<&'b V>> {
        for (i, r) in rows.iter().enumerate() {
            if self.when(&r["when"])? {
                if self.trace {
                    self.event("row", json!(i));
                }
                return Ok(Some(r));
            }
        }
        Ok(None)
    }
    fn rule(&mut self, id: &str, scored: bool) -> Result<bool> {
        let r = self.p.get("rule", id)?;
        let matched = self.when(&r["when"])?;
        if self.trace {
            self.event("rule", json!({"id":id,"matched":matched}));
        }
        if matched {
            let score = if scored {
                r["score"].as_f64().unwrap_or_default() as i32
            } else {
                0
            };
            let total = self
                .total
                .checked_add(score)
                .ok_or_else(|| err("E_SCORE_OVERFLOW", "Ruleset total overflow"))?;
            if let Some(set) = r.get("set") {
                // Evaluate the entire assignment against the pre-rule snapshot.
                let mut values = self.values(set)?;
                for (k, v) in values.as_object_mut().unwrap() {
                    self.vars[&k[5..]] = if self.trace { v.clone() } else { v.take() };
                }
                if self.trace {
                    self.event("assigned", values)
                }
            }
            if self.trace && scored && !r["score"].is_null() {
                self.event("score", json!({"id":id,"points":score,"total":total}));
            }
            self.total = total;
        }
        Ok(matched)
    }
    fn ruleset(&mut self, id: &str) -> Result<V> {
        let rs = self.p.get("ruleset", id)?;
        let veto = rs["mode"] == "VETO";
        self.total = 0;
        for name in items(&rs["rules"]) {
            if self.rule(text(name), !veto)? && veto {
                if self.trace {
                    self.event("veto", name.clone());
                }
                return Ok(json!("DECLINE"));
            }
        }
        if veto {
            return Ok(json!("PASS"));
        }
        Ok(self
            .choose(items(&rs["conclusion"]))?
            .ok_or_else(|| failure("missing conclusion"))?["signal"]
            .clone())
    }
    fn pipeline(&mut self, id: &str) -> Result<Option<V>> {
        let p = self.p.get("pipeline", id)?;
        let old_service = std::mem::replace(&mut self.service, json!({}));
        let old_results = std::mem::replace(&mut self.results, json!({}));
        self.stack.push(id.into());
        let result = self.run_steps(id, p).map_err(|e| {
            e.at(
                &self.p.origins[&("pipeline".into(), id.into())],
                "/pipeline",
            )
        });
        self.stack.pop();
        self.service = old_service;
        self.results = old_results;
        result
    }
    fn run_steps(&mut self, pipeline: &str, p: &V) -> Result<Option<V>> {
        if !self.when(&p["when"])? {
            if self.trace {
                self.event("skipped", V::Null);
            }
            return Ok(None);
        }
        let plan = self
            .p
            .steps
            .get(pipeline)
            .ok_or_else(|| failure("missing step plan"))?;
        let rows = items(&p["steps"]);
        let mut next = plan.entry(rows);
        while next != "end" {
            let step = plan
                .offsets
                .get(next)
                .and_then(|i| rows.get(*i))
                .ok_or_else(|| failure("invalid step"))?;
            let kind = step_kind(step)?;
            let id = text(&step[kind]);
            let run = self.when(&step["when"])?;
            if self.trace {
                self.event(if run { "step" } else { "skipped" }, json!(next));
            }
            if kind == "router" {
                let (fallback, routes) = items(&step["routes"])
                    .split_last()
                    .ok_or_else(|| failure("missing default route"))?;
                let selected = if run { self.choose(routes)? } else { None };
                next = text(&selected.unwrap_or(fallback)["next"]);
                if self.trace {
                    self.event("edge", json!(next));
                }
                continue;
            }
            next = text(&step["next"]);
            match kind {
                "state" => {
                    if run {
                        self.write_state(id, step)?
                    }
                }
                "service" => {
                    if run {
                        self.service_step(id, step)?
                    }
                }
                _ => {
                    let mut res = json!({"status":"SKIPPED"});
                    if run {
                        res = json!({"status":"COMPLETED"});
                        match kind {
                            "rule" => res["matched"] = json!(self.rule(id, false)?),
                            "ruleset" => {
                                self.stack.push(id.into());
                                res["signal"] = self.ruleset(id)?;
                                self.stack.pop();
                            }
                            "pipeline" => {
                                if let Some(child) = self.pipeline(id)? {
                                    res["signal"] = child["outcome"].clone()
                                } else {
                                    res["status"] = json!("SKIPPED")
                                }
                            }
                            _ => return Err(failure("invalid step")),
                        }
                    }
                    self.results[text(&step["id"])] = res;
                }
            }
        }
        let row = self
            .choose(items(&p["decision"]))?
            .ok_or_else(|| failure("missing default"))?;
        let mut response = row["results"].clone();
        if let Some(v) = response.get_mut("set") {
            *v = self.values(v)?
        }
        Ok(Some(response))
    }
}
