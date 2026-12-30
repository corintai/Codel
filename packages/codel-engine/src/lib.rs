//! Codel Engine. Per-request data, provider calls, transactions and replay.
use codel_lang::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
mod driver;
mod identity;
pub use identity::{generate_id, IdKind};
mod profile;
pub use profile::{profile, profile_detailed, Metrics};
mod eval;
pub use driver::{evaluate_event, evaluate_tape, start, Continuation, Progress};
mod external;
pub use external::StaticList;
mod feature;
mod window;
pub use feature::{
    feature_rows, integer_average, typed_aggregate_response, validate_aggregate_response,
    NumericAggregate,
};
pub use window::WindowBounds;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct Call {
    pub kind: String,
    pub id: String,
    pub binding: String,
    pub declaration: V,
    pub args: V,
    pub as_of: i64,
}
/// Dispatch independent, read-only calls with one shared batch clock.
pub type BatchReader<'a> = dyn Fn(&[Call]) -> Vec<Result<V>> + Send + Sync + 'a;

/// Implement one scoped host binding. A commit must compare every observed revision
/// and apply all writes atomically. Provider values are data, never policy source.
pub trait Provider: Send + Sync {
    /// Resolve trusted signatures before evaluating expressions. Ordinary
    /// callbacks already receive a prepared program from their host.
    fn bound_program(&self, _program: &Program) -> Result<Option<std::sync::Arc<Program>>> {
        Ok(None)
    }
    /// Offline providers can supply original clocks for civil window calculations.
    fn recorded_observations(&self) -> &[Observation] {
        &[]
    }
    fn call(&self, call: &Call) -> Result<V>;
    /// Return a trusted scalar signature without exposing the delivery configuration.
    fn action_parameter_type(&self, _destination: &str, _key: &str) -> Option<&str> {
        None
    }
    /// Check resolved parameters before State commit, without delivering the Action.
    fn validate_action(&self, _destination: &str, _intent: &V) -> Result<()> {
        Ok(())
    }
    /// Validate a parallel member without issuing any provider I/O.
    fn prepare_call(&self, _call: &Call) -> Result<()> {
        Ok(())
    }
    /// Bind clocks and other per-request resources once, before any provider I/O.
    fn begin_request(&self) -> Option<Box<dyn Provider + '_>> {
        None
    }
    /// Opt into gathering read-only model calls across independent requests.
    fn model_batch_reader(&self) -> Option<Box<BatchReader<'_>>> {
        None
    }
    /// Dispatch a bounded group of reads and return one reply per call in input order.
    fn parallel(&self, calls: &[Call]) -> Vec<Result<V>> {
        parallel_calls(self, calls, None)
    }

    /// Custom batch providers retain their scheduling and can supply individual
    /// timings when available. Never attribute a batch duration to each call.
    fn parallel_timed(&self, calls: &[Call], _durations: &mut [Option<u64>]) -> Vec<Result<V>> {
        self.parallel(calls)
    }
}

/// Default concurrent dispatch, optionally collecting timings in input order.
pub fn parallel_calls<P: Provider + ?Sized>(
    provider: &P,
    calls: &[Call],
    mut durations: Option<&mut [Option<u64>]>,
) -> Vec<Result<V>> {
    let timed = durations.is_some();
    std::thread::scope(|scope| {
        let tasks: Vec<_> = calls
            .iter()
            .map(|call| {
                std::thread::Builder::new().spawn_scoped(scope, move || {
                    let start = timed.then(std::time::Instant::now);
                    let reply = provider.call(call);
                    (reply, start.map(|s| s.elapsed().as_micros() as u64))
                })
            })
            .collect();
        tasks
            .into_iter()
            .enumerate()
            .map(|(index, task)| {
                let task = task.map_err(|_| err("E_PROVIDER", "cannot start parallel provider"))?;
                let (reply, duration) = task
                    .join()
                    .map_err(|_| err("E_PROVIDER", "parallel provider panicked"))?;
                if let Some(slot) = durations.as_deref_mut().and_then(|d| d.get_mut(index)) {
                    *slot = duration;
                }
                reply
            })
            .collect()
    })
}
/// Keep ordered tapes and thread-affine foreign callbacks on the caller thread.
pub struct OrderedProvider<F>(pub F);
impl<F: Fn(&Call) -> Result<V> + Send + Sync> Provider for OrderedProvider<F> {
    fn call(&self, call: &Call) -> Result<V> {
        (self.0)(call)
    }
    fn parallel(&self, calls: &[Call]) -> Vec<Result<V>> {
        calls.iter().map(&self.0).collect()
    }
}
impl<F: Fn(&Call) -> Result<V> + Send + Sync> Provider for F {
    fn parallel_timed(&self, calls: &[Call], durations: &mut [Option<u64>]) -> Vec<Result<V>> {
        parallel_calls(self, calls, Some(durations))
    }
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
type ActionTypes = BTreeMap<String, BTreeMap<String, String>>;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Record {
    /// Only types actually checked for routed intents. Never include credentials or endpoints.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub action_types: ActionTypes,
    pub limits: ExecutionLimits,
    pub revision: String,
    /// Absent for historical records and policies evaluated without an offline Catalog.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "record_catalog"
    )]
    pub catalog_revision: Option<String>,
    pub facts: V,
    /// Exact JSON for numeric overrides on rejected inputs, including siblings missing from
    /// decoded facts (for example a fractional token rounded to an integer).
    /// Never present on an accepted input.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rejected_facts: BTreeMap<String, String>,
    /// Original fields on ordinary records whose fractions rounded to integers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub numeric_facts: BTreeMap<String, String>,
    pub as_of: i64,
    pub observations: Vec<Observation>,
    /// Absent on legacy recordings which inferred tracing from the events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_enabled: Option<bool>,
    pub trace: Vec<V>,
    pub result: Result<V>,
}
// Only absence selects the legacy path. An explicit null is not a revision.
fn record_catalog<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}
mod trace;
pub use trace::ExecutionDetails;

struct Run<'a> {
    details: Option<&'a mut trace::Tree>,
    diagnostics: Option<&'a mut Vec<V>>,
    p: &'a Program,
    provider: driver::Driver<'a>,
    record: Record,
    trace: bool,
    collect: bool,
    replay_types: Option<&'a ActionTypes>,
    windows: window::WindowHistory<'a>,
    remaining: ExecutionLimits,
    vars: V,
    outputs: V,
    results: V,
    total: i32,
    stack: Vec<String>,
    cache: BTreeMap<String, V>,
    // Custom providers and replay must use one binding across all reads of a source.
    observed_timestamps: BTreeMap<String, String>,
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
// Host JSON libraries disagree about the representation of 1, 1.0 and 1e0.
// Canonicalize only request fields. Policy literals and provider values retain
// their types, and the ordinary contract check still rejects invalid inputs.
fn decode_request(fields: &V, data: &mut V) {
    fn decode_number(t: &str, v: &mut V) {
        if !matches_type(v, "NUMBER") {
            return;
        }
        let Some(n) = v.as_f64() else { return };
        match t {
            "INTEGER" if v.is_f64() && n.fract() == 0.0 && n.abs() <= MAX_INT as f64 => {
                *v = json!(n as i64);
            }
            "NUMBER" if !v.is_f64() || n == 0.0 => *v = json!(if n == 0.0 { 0.0 } else { n }),
            _ => {}
        }
    }
    for (k, f) in pairs(fields) {
        let Some(v) = data.get_mut(k) else { continue };
        match text(&f["type"]) {
            "OBJECT" => decode_request(&f["fields"], v),
            "ARRAY" => {
                if let Some(xs) = v.as_array_mut() {
                    for x in xs {
                        decode_number(text(&f["items"]), x);
                    }
                }
            }
            t => decode_number(t, v),
        }
    }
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
    let request = provider.begin_request();
    let provider = request.as_deref().unwrap_or(provider);
    driver::complete(run_policy(
        p,
        driver::Driver::Inline(provider),
        facts,
        as_of,
        limits,
        collect,
        trace,
        None,
    ))
}
/// Capture the selected Pipeline's execution separately from the replayable record.
/// Registry selection still runs normally, without creating diagnostic entries.
pub fn record_detailed(
    p: &Program,
    provider: &dyn Provider,
    facts: V,
    as_of: i64,
) -> (Record, ExecutionDetails) {
    let request = provider.begin_request();
    let mut details = trace::Tree::default();
    let binding = provider.bound_program(p);
    let p = binding
        .as_ref()
        .ok()
        .and_then(|p| p.as_deref())
        .unwrap_or(p);
    let mut run = new_run(
        p,
        driver::Driver::Inline(request.as_deref().unwrap_or(provider)),
        facts,
        as_of,
        ExecutionLimits::default(),
        true,
        false,
        None,
    );
    let result = binding
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|_| driver::complete(run.decision(Some(&mut details))));
    let record = run.finish(result);
    (record, details.finish())
}

/// Internal commit boundary for a durable coordinator. Never expose the tentative
/// response to a caller until the exact returned batch has committed.
pub fn prepare(
    p: &Program,
    provider: &dyn Provider,
    facts: V,
    as_of: i64,
) -> Result<(V, Option<Call>)> {
    let bound = provider.bound_program(p)?;
    let p = bound.as_deref().unwrap_or(p);
    let request = provider.begin_request();
    let mut run = new_run(
        p,
        driver::Driver::Inline(request.as_deref().unwrap_or(provider)),
        facts,
        as_of,
        ExecutionLimits::default(),
        false,
        false,
        None,
    );
    driver::complete(run.prepare_decision(None))
}
/// Evaluate a named projection using a single request clock, budget and feature cache.
pub fn feature_values(
    p: &Program,
    ids: &[&str],
    provider: &dyn Provider,
    facts: V,
    as_of: i64,
) -> Result<V> {
    let bound = provider.bound_program(p)?;
    let p = bound.as_deref().unwrap_or(p);
    for id in ids {
        p.get("feature", id)?;
    }
    let request = provider.begin_request();
    let mut run = new_run(
        p,
        driver::Driver::Inline(request.as_deref().unwrap_or(provider)),
        facts,
        as_of,
        ExecutionLimits::default(),
        false,
        false,
        None,
    );
    run.validate_facts()?;
    let mut values = json!({});
    for id in ids {
        values[*id] = driver::complete(run.observe("feature", id))?;
    }
    Ok(values)
}
#[allow(clippy::too_many_arguments)]
fn new_run<'a>(
    p: &'a Program,
    provider: driver::Driver<'a>,
    facts: V,
    as_of: i64,
    limits: ExecutionLimits,
    collect: bool,
    trace: bool,
    diagnostics: Option<&'a mut Vec<V>>,
) -> Run<'a> {
    let observations = match &provider {
        driver::Driver::Inline(host) => host.recorded_observations(),
        driver::Driver::Deferred(_) => &[],
    };
    Run {
        details: None,
        diagnostics,
        collect,
        replay_types: None,
        windows: observations.iter().map(|o| &o.call).collect(),
        remaining: limits.clone(),
        p,
        provider,
        trace,
        vars: json!({}),
        results: json!({}),
        outputs: json!({}),
        total: 0,
        stack: vec![],
        cache: BTreeMap::new(),
        observed_timestamps: BTreeMap::new(),
        writes: BTreeMap::new(),
        baseline: BTreeMap::new(),
        formula: false,
        record: Record {
            rejected_facts: Default::default(),
            numeric_facts: Default::default(),
            action_types: Default::default(),
            limits,
            revision: p.revision.clone(),
            catalog_revision: p.catalog_revision.clone(),
            facts,
            as_of,
            observations: vec![],
            trace_enabled: Some(trace),
            trace: vec![],
            result: Ok(V::Null),
        },
    }
}
#[allow(clippy::too_many_arguments)]
async fn run_policy(
    p: &Program,
    provider: driver::Driver<'_>,
    facts: V,
    as_of: i64,
    limits: ExecutionLimits,
    collect: bool,
    trace: bool,
    diagnostics: Option<(&mut Vec<V>, Option<&mut trace::Tree>)>,
) -> Record {
    let (log, details) = match diagnostics {
        Some((events, tree)) => (Some(events), tree),
        None => (None, None),
    };
    let binding = match &provider {
        driver::Driver::Inline(host) => host.bound_program(p),
        driver::Driver::Deferred(_) => Ok(None),
    };
    let mut run = new_run(
        binding
            .as_ref()
            .ok()
            .and_then(|p| p.as_deref())
            .unwrap_or(p),
        provider,
        facts,
        as_of,
        limits,
        collect,
        trace,
        log,
    );
    let result = match &binding {
        Ok(_) => run.decision(details).await,
        Err(e) => Err(e.clone()),
    };
    run.finish(result)
}
impl Run<'_> {
    fn finish(mut self, result: Result<V>) -> Record {
        if let Err(e) = &result {
            self.event("error", json!(e.code))
        }
        if let Some(tree) = self.details {
            tree.capture_features(self.cache);
        }
        self.record.result = result.map_err(|e| e.stage("execute"));
        self.record
    }
}
impl Record {
    /// After number_rejection has checked a tape, keep the tokens that
    /// would lose their original numeric classification on reuse.
    /// A previous rejection may now be a valid NUMBER request.
    pub fn inherit_input_numbers(&mut self, source: &Self) {
        self.numeric_facts.clone_from(&source.numeric_facts);
        for (key, text) in &source.rejected_facts {
            if serde_json::from_str(text).is_ok_and(request::rounded_integer) {
                self.numeric_facts.insert(key.clone(), text.clone());
            }
        }
    }

    /// Recheck the original tokens against the selected policy. The stored
    /// error itself is never used as proof of rejection.
    pub fn number_rejection(&self, p: &Program, trace: bool) -> Result<Option<Self>> {
        let bad = || err("E_REPLAY", "invalid rejected input evidence").stage("replay");
        let mut rejected = false;
        if !self.numeric_facts.is_empty() && !self.rejected_facts.is_empty() {
            return Err(bad());
        }
        for (name, source) in self.rejected_facts.iter().chain(&self.numeric_facts) {
            check_unique_json(source.as_bytes()).map_err(|_| bad())?;
            let raw: &serde_json::value::RawValue =
                serde_json::from_str(source).map_err(|_| bad())?;
            if !request::contains_number(raw)
                || (!self.numeric_facts.is_empty() && !request::rounded_integer(raw))
                || !request::matches_decoded(raw, self.facts.get(name))
            {
                return Err(bad());
            }
            if request::field(&p.input["fields"][name], raw).is_err()
                || serde_json::from_str::<serde_json::Value>(raw.get()).is_err()
            {
                rejected = true;
            }
        }
        if !rejected {
            return Ok(None);
        }
        let mut evidence = self.rejected_facts.clone();
        evidence.extend(self.numeric_facts.clone());
        Ok(Some(Self {
            numeric_facts: Default::default(),
            action_types: Default::default(),
            limits: self.limits.clone(),
            revision: p.revision.clone(),
            catalog_revision: p.catalog_revision.clone(),
            facts: self.facts.clone(),
            rejected_facts: evidence,
            as_of: self.as_of,
            observations: vec![],
            trace_enabled: Some(trace),
            trace: if trace {
                vec![json!({"path":[],"event":"error","data":"E_INPUT_SCHEMA"})]
            } else {
                vec![]
            },
            result: Err(request::invalid()),
        }))
    }
}

/// Replay through a closed, ordered tape. No live provider is accepted.
pub fn replay(p: &Program, rec: &Record) -> Result<Record> {
    verify_record(p, rec, false, || false)
}

/// Strict replay followed by positional trace reconstruction for an
/// untraced record. Cancellation stops before returning any more replies.
pub fn replay_traced(p: &Program, rec: &Record, cancelled: impl Fn() -> bool) -> Result<Record> {
    verify_record(p, rec, true, cancelled)
}

fn verify_record(
    p: &Program,
    rec: &Record,
    require_trace: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Record> {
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
    if rec.catalog_revision.is_some() && p.catalog_revision != rec.catalog_revision {
        return Err(err(
            "E_REPLAY",
            "supply the exact Catalog snapshot used to record this decision",
        )
        .stage("replay"));
    }
    let reproduce = |trace| {
        if let Some(rejection) = rec.number_rejection(p, trace)? {
            return Ok(rejection);
        }
        if !rec.rejected_facts.is_empty() {
            return Err(mismatch());
        }
        let mut tape = rec.observations.iter();
        let mut actual = driver::evaluate_frozen(
            p,
            rec.facts.clone(),
            rec.as_of,
            rec.limits.clone(),
            trace,
            window::WindowHistory::Replay(rec),
            |calls| {
                if cancelled() {
                    return Err(err("E_CANCELLED", "replay cancelled").stage("replay"));
                }
                calls
                    .iter()
                    .map(|call| {
                        tape.next()
                            .filter(|o| o.call == *call)
                            .map(|o| o.response.clone())
                            .ok_or_else(mismatch)
                    })
                    .collect()
            },
        )
        .map_err(|(error, _)| *error)?;
        if tape.len() != 0 {
            return Err(mismatch());
        }
        // Earlier fixtures used the numeric preflight diagnostic without
        // retaining tokens. Accept it only when the saved input itself
        // independently reproduces a numeric rejection.
        if rec.result == Err(request::invalid())
            && actual
                .result
                .as_ref()
                .is_err_and(|e| e.code == "E_INPUT_SCHEMA")
            && request::object(
                &p.input["fields"],
                &serde_json::value::to_raw_value(&rec.facts).map_err(|_| mismatch())?,
            )
            .is_err()
        {
            actual.result = Err(request::invalid());
        }
        // Older recordings did not carry dynamic signatures. A bound program
        // still validates them, but the returned wire representation stays intact.
        // number_rejection already checked these tokens against the saved facts.
        actual.numeric_facts.clone_from(&rec.numeric_facts);
        if rec.action_types.is_empty() {
            actual.action_types.clear();
        }
        Ok(actual)
    };
    let traced = rec.trace_enabled.unwrap_or(!rec.trace.is_empty());
    let mut actual = reproduce(traced)?;
    // Preserve the wire representation when replaying recordings predating the flag.
    actual.trace_enabled = rec.trace_enabled;
    actual.catalog_revision.clone_from(&rec.catalog_revision);
    if actual != *rec {
        return Err(mismatch());
    }
    if require_trace && !traced {
        actual = reproduce(true)?;
        if actual.observations != rec.observations || actual.result != rec.result {
            return Err(mismatch());
        }
    }
    Ok(actual)
}
impl<'a> Run<'a> {
    fn check_action_parameter(&mut self, decl: &V, key: &str, value: &V) -> Result<()> {
        eval::scalar(value)?;
        let id = text(&decl["id"]);
        let destination = decl["to"].as_str();
        let declared = decl["params"][key].as_str();
        // Only baseline replay can supply a missing live signature. A bound
        // declaration or an offline Catalog always takes precedence.
        let ty = declared.or_else(|| {
            let to = destination?;
            match &self.provider {
                driver::Driver::Inline(provider) => provider.action_parameter_type(to, key),
                driver::Driver::Deferred(_)
                    if self.p.catalog_revision.is_none() && decl.get("params").is_none() =>
                {
                    let ty = self.replay_types?.get(id)?.get(key)?.as_str();
                    matches!(ty, "STRING" | "BOOLEAN" | "NUMBER" | "INTEGER").then_some(ty)
                }
                _ => None,
            }
        });
        if let Some(ty) = ty {
            // A live Record can also be verified against a matching offline
            // Catalog. Preserve its original projection in that case.
            if self.collect
                && destination.is_some()
                && (self.p.catalog_revision.is_none()
                    || self.replay_types.is_some_and(|types| !types.is_empty()))
            {
                self.record
                    .action_types
                    .entry(id.to_owned())
                    .or_default()
                    .insert(key.to_owned(), ty.to_owned());
            }
            if !matches_type(value, ty) {
                return Err(failure("invalid Action parameter type"));
            }
        }
        Ok(())
    }

    fn event(&mut self, kind: &str, data: V) {
        if self.trace {
            if let Some(tree) = &mut self.details {
                tree.event(self.record.trace.len());
            }
            self.record
                .trace
                .push(json!({"path":self.stack,"event":kind,"data":data}));
        }
    }
    async fn call(&mut self, k: &str, id: &str, decl: &V, args: V) -> Result<V> {
        self.reserve_calls(1)?;
        let call = Call {
            kind: k.into(),
            id: id.into(),
            binding: text(&decl["from"]).into(),
            declaration: decl.clone(),
            args,
            as_of: self.record.as_of,
        };
        let response = self.provider.invoke(&call).await;
        self.record_reply(call, &response);
        response
    }
    fn reserve_calls(&mut self, n: u64) -> Result<()> {
        self.remaining.max_provider_calls = self
            .remaining
            .max_provider_calls
            .checked_sub(n)
            .ok_or_else(|| err("E_EXECUTION_LIMIT", "provider call limit"))?;
        Ok(())
    }
    fn record_reply(&mut self, call: Call, response: &Result<V>) {
        if self.collect {
            self.record.observations.push(Observation {
                call,
                response: response.clone(),
            })
        }
    }
    fn validate_facts(&mut self) -> Result<()> {
        decode_request(&self.p.input["fields"], &mut self.record.facts);
        check_fields(&self.p.input["fields"], &self.record.facts)
    }
    async fn prepare_decision(
        &mut self,
        mut details: Option<&'a mut trace::Tree>,
    ) -> Result<(V, Option<Call>)> {
        self.validate_facts()?;
        let p = self.p;
        // A standalone detailed record still starts at the selected pipeline.
        // Only the combined CLI profile also captures the registry search.
        if self.trace {
            self.details = details.take();
            if let Some(tree) = &mut self.details {
                tree.open("registry", json!({}));
            }
        }
        let row = self
            .choose(items(&p.registry))
            .await?
            .ok_or_else(|| err("E_NO_PIPELINE_MATCH", "no Registry route"))?;
        let entry = text(&row["pipeline"]);
        if let Some(tree) = &mut self.details {
            tree.set("next", json!(entry));
            tree.close();
        } else {
            self.details = details;
        }
        let result = self
            .pipeline(entry)
            .await?
            .ok_or_else(|| err("E_PIPELINE_SKIPPED", "entry guard failed"))?;
        if !self.writes.is_empty() {
            let mut batch = Vec::new();
            for (id, value) in &self.writes {
                let d = p.get("state", id)?;
                batch.push(json!({"id":id,"from":d["from"],"key":self.fact(text(&d["key"]))?,"baseline":self.baseline[id],"value":value}));
            }
            self.reserve_calls(1)?;
            let commit = Call {
                kind: "commit".into(),
                id: String::new(),
                binding: String::new(),
                declaration: V::Null,
                args: json!(batch),
                as_of: self.record.as_of,
            };
            return Ok((result, Some(commit)));
        }
        Ok((result, None))
    }
    async fn decision(&mut self, details: Option<&'a mut trace::Tree>) -> Result<V> {
        let (result, commit) = self.prepare_decision(details).await?;
        if let Some(call) = commit {
            let result = self.provider.invoke(&call).await;
            self.record_reply(call, &result);
            // After dispatch, only an explicit rejection establishes that no writes occurred.
            let result = match result {
                Ok(v) if v["committed"] == true => Ok(()),
                Ok(v) if v["committed"] == false => Err(err("E_STATE_COMMIT", "commit rejected")),
                Err(e)
                    if matches!(
                        e.code.as_str(),
                        "E_STATE_CONFLICT" | "E_REPLAY" | "E_EXECUTION_LIMIT"
                    ) =>
                {
                    Err(e)
                }
                Err(e) if matches!(e.code.as_str(), "E_STATE_ROUTE" | "E_PROVIDER_BUSY") => {
                    Err(err("E_STATE_COMMIT", e.message))
                }
                Err(e) => Err(err(
                    "E_STATE_COMMIT",
                    format!("commit outcome unknown: {}", e.message),
                )),
                Ok(_) => Err(err(
                    "E_STATE_COMMIT",
                    "commit outcome unknown: missing confirmation",
                )),
            };
            if self.trace {
                self.event("commit", json!(result.is_ok()));
            }
            result?;
        }
        Ok(result)
    }
    async fn when(&mut self, v: &V) -> Result<bool> {
        self.when_at(v, None).await
    }
    async fn when_at(&mut self, v: &V, row: Option<usize>) -> Result<bool> {
        if v.is_null() {
            return Ok(true);
        }
        let mut operands = None;
        if let Some(tree) = &mut self.details {
            let node = if v.is_string() {
                json!({"expression":v})
            } else {
                json!({"operator":pairs(v).next().map(|(op, _)| op)})
            };
            tree.open("conditions", node);
            if let Some(row) = row {
                tree.set("row", json!(row));
            }
            if v.is_string() && tree.recording() {
                operands = Some(json!({}));
            }
        }
        let result = self.condition(v, operands.as_mut()).await;
        if let (Some(tree), Ok(hit)) = (&mut self.details, &result) {
            if let Some(V::Object(fields)) = operands {
                for (key, value) in fields {
                    tree.set(&key, value);
                }
            }
            tree.set("result", json!(hit));
            tree.close();
        }
        if let Some(log) = self.diagnostics.as_mut() {
            let source = v
                .as_str()
                .or_else(|| pairs(v).next().map(|(k, _)| k.as_str()));
            log.push(
                json!({"kind":"condition","source":source,"result":result,"scope":self.stack}),
            );
        }
        result
    }
    async fn condition(&mut self, v: &V, item: Option<&mut V>) -> Result<bool> {
        if v.is_null() {
            return Ok(true);
        }
        if let Some(s) = v.as_str() {
            let expr = &self.p.expressions[s];
            if self.diagnostics.is_none() && item.is_none() {
                if let Some(result) = self.simple_guard(expr) {
                    return result;
                }
            }
            return self
                .eval_with_operands(expr, item)
                .await?
                .as_bool()
                .ok_or_else(|| failure("expected Boolean condition"));
        }
        let (k, xs) = pairs(v).next().ok_or_else(|| failure("condition"))?;
        for (i, x) in items(xs).iter().enumerate() {
            let hit = Box::pin(self.when(x)).await?;
            if k == "not" {
                return Ok(!hit);
            }
            if hit == (k == "any") {
                if let Some(log) = self.diagnostics.as_mut() {
                    for skipped in &items(xs)[i + 1..] {
                        if let Some(tree) = &mut self.details {
                            tree.skip(log.len());
                        }
                        log.push(json!({"kind":"skip","reason":"short_circuit","group":k,"condition":skipped}));
                    }
                }
                return Ok(hit);
            }
        }
        Ok(k == "all")
    }
    async fn choose<'b>(&mut self, rows: &'b [V]) -> Result<Option<&'b V>> {
        for (i, r) in rows.iter().enumerate() {
            if self.when_at(&r["when"], Some(i)).await? {
                if let Some(tree) = &mut self.details {
                    tree.set("row", json!(i));
                    if r.get("when").is_none() {
                        tree.set("default", json!(true));
                    }
                }
                if self.trace {
                    self.event("row", json!(i));
                }
                return Ok(Some(r));
            }
        }
        Ok(None)
    }
    async fn assign(&mut self, r: &V, rule: Option<&str>) -> Result<()> {
        if let Some(set) = r.get("set") {
            // Evaluate against the snapshot before any assignment.
            let p = self.p;
            let mut values = self
                .values_at(set, Some(&p.types.variables), |key, e| match rule {
                    Some(id) => p.locate(e, "rule", id, &format!("/set/{key}")),
                    None => e,
                })
                .await?;
            for (k, v) in values.as_object_mut().unwrap() {
                self.vars[&k[5..]] = if self.trace { v.clone() } else { v.take() };
            }
            if self.trace {
                self.event("assigned", values)
            }
        }
        Ok(())
    }
    async fn table(&mut self, id: &str) -> Result<V> {
        if let Some(tree) = &mut self.details {
            tree.open(
                "table",
                trace::resource(id, self.p.get("table", id).unwrap_or(&V::Null)),
            );
        }
        let row = self
            .choose(&self.p.table_rows[id])
            .await?
            .ok_or_else(|| failure("missing table default"))?;
        self.assign(row, None).await?;
        let signal = row.get("signal").cloned().unwrap_or_else(|| json!("PASS"));
        if let Some(tree) = &mut self.details {
            tree.set("signal", signal.clone());
            tree.close();
        }
        Ok(signal)
    }
    async fn rule(&mut self, id: &str, scored: bool) -> Result<bool> {
        let timer = self.diagnostics.as_ref().map(|_| std::time::Instant::now());
        let result = self.evaluate_rule(id, scored).await.map_err(|e| {
            let e = self.p.locate(e, "rule", id, "");
            self.stack.iter().rev().fold(e, |e, caller| e.via(caller))
        });
        if let Some(start) = timer {
            self.timing("rule", id, start);
        }
        result
    }
    async fn evaluate_rule(&mut self, id: &str, scored: bool) -> Result<bool> {
        let r = self.p.get("rule", id)?;
        if let Some(tree) = &mut self.details {
            tree.open(
                if tree.in_ruleset() { "rules" } else { "rule" },
                trace::resource(id, r),
            );
        }
        let matched = self
            .when(&r["when"])
            .await
            .map_err(|e| self.p.locate(e, "rule", id, "/when"))?;
        if self.trace {
            self.event("rule", json!({"id":id,"matched":matched}));
        }
        let score = if matched && scored {
            r["score"].as_f64().unwrap_or_default() as i32
        } else {
            0
        };
        if let Some(tree) = &mut self.details {
            tree.rule_result(id, r, matched);
            if scored {
                tree.set("score", json!(score));
            }
        }
        if matched {
            let total = self.total.checked_add(score).ok_or_else(|| {
                self.p.locate(
                    err("E_SCORE_OVERFLOW", "Ruleset total overflow"),
                    "rule",
                    id,
                    "/score",
                )
            })?;
            self.assign(r, Some(id)).await?;
            if self.trace && scored && !r["score"].is_null() {
                self.event("score", json!({"id":id,"points":score,"total":total}));
            }
            self.total = total;
        }
        if let Some(tree) = &mut self.details {
            tree.close();
        }
        Ok(matched)
    }
    async fn ruleset(&mut self, id: &str) -> Result<V> {
        let rs = self.p.get("ruleset", id)?;
        let veto = rs["mode"] == "VETO";
        if let Some(tree) = &mut self.details {
            let mut node = trace::resource(id, rs);
            node["mode"] = json!(if veto { "VETO" } else { "ALL" });
            node["rules"] = json!([]);
            tree.open("ruleset", node);
        }
        let mut vetoed_by = None;
        self.total = 0;
        for name in items(&rs["rules"]) {
            if self.rule(text(name), !veto).await? && veto {
                if self.trace {
                    self.event("veto", name.clone());
                }
                vetoed_by = Some(name);
                break;
            }
        }
        if let Some(tree) = &mut self.details {
            if !veto {
                tree.set("total_score", json!(self.total));
            }
            tree.open("conclusion", json!({}));
            if let Some(rule) = vetoed_by {
                tree.set("vetoed_by", rule.clone());
            }
        }
        let signal = if veto {
            json!(if vetoed_by.is_some() {
                "DECLINE"
            } else {
                "PASS"
            })
        } else {
            self.choose(items(&rs["conclusion"]))
                .await?
                .ok_or_else(|| failure("missing conclusion"))?["signal"]
                .clone()
        };
        if let Some(tree) = &mut self.details {
            tree.set("signal", signal.clone());
            tree.close();
            tree.close();
        }
        Ok(signal)
    }
    async fn pipeline(&mut self, id: &str) -> Result<Option<V>> {
        let p = self.p.get("pipeline", id)?;
        let old_outputs = std::mem::replace(&mut self.outputs, json!({}));
        let old_results = std::mem::replace(&mut self.results, json!({}));
        if let Some(tree) = &mut self.details {
            let mut node = trace::resource(id, p);
            node["steps"] = json!([]);
            tree.open("pipeline", node);
        }
        self.stack.push(id.into());
        let result = self.run_steps(id, p).await.map_err(|e| {
            e.at(
                &self.p.origins[&("pipeline".into(), id.into())],
                "/pipeline",
            )
        });
        self.stack.pop();
        self.outputs = old_outputs;
        self.results = old_results;
        if let (Some(tree), Ok(output)) = (&mut self.details, &result) {
            tree.set(
                "status",
                json!(if output.is_some() {
                    "COMPLETED"
                } else {
                    "SKIPPED"
                }),
            );
            tree.close();
        }
        result
    }
    async fn run_steps(&mut self, pipeline: &str, p: &V) -> Result<Option<V>> {
        if !self.when(&p["when"]).await? {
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
        let rows = items(&p["step"]);
        let mut next = plan.entry(rows);
        while next != "end" {
            let step = plan
                .offsets
                .get(next)
                .and_then(|i| rows.get(*i))
                .ok_or_else(|| failure("invalid step"))?;
            let timer = self.diagnostics.as_ref().map(|_| std::time::Instant::now());
            let kind = step_kind(step)?;
            let id = text(&step[kind]);
            if let Some(tree) = &mut self.details {
                let mut node = json!({"id":next,"kind":kind});
                if !id.is_empty() {
                    node["target"] = json!(id);
                }
                tree.open("steps", node);
            }
            let run = self.when(&step["when"]).await?;
            if self.trace {
                self.event(if run { "step" } else { "skipped" }, json!(next));
            }
            if !run {
                if let Some(log) = self.diagnostics.as_mut() {
                    if let Some(tree) = &mut self.details {
                        tree.skip(log.len());
                    }
                    log.push(json!({"kind":"skip","step":next,"reason":"guard_false"}));
                }
            }
            if kind == "router" {
                let (fallback, routes) = items(&step["route"])
                    .split_last()
                    .ok_or_else(|| failure("missing default route"))?;
                if let Some(tree) = &mut self.details {
                    tree.open("route", json!({}));
                }
                let selected = if run {
                    self.choose(routes).await?
                } else {
                    None
                };
                next = text(&selected.unwrap_or(fallback)["next"]);
                if let Some(tree) = &mut self.details {
                    if selected.is_none() {
                        tree.set("row", json!(routes.len()));
                        tree.set("default", json!(true));
                    }
                    tree.set("next", json!(next));
                    tree.close();
                    tree.set("status", json!(if run { "COMPLETED" } else { "SKIPPED" }));
                    tree.close();
                }
                if self.trace {
                    self.event("edge", json!(next));
                }
                if let Some(start) = timer {
                    self.timing("step", text(&step["id"]), start);
                }
                continue;
            }
            next = text(&step["next"]);
            match kind {
                "state" => {
                    if run {
                        self.write_state(id, step).await?
                    }
                }
                "parallel" => {
                    let members = items(&step["parallel"]);
                    let status = if run {
                        self.parallel(members).await?;
                        if members
                            .iter()
                            .any(|m| self.results[text(&m["id"])]["status"] == "FAILED")
                        {
                            "FAILED"
                        } else {
                            "COMPLETED"
                        }
                    } else {
                        for member in members {
                            self.results[text(&member["id"])] = json!({"status":"SKIPPED"});
                        }
                        "SKIPPED"
                    };
                    self.results[text(&step["id"])] = json!({"status":status});
                }
                "service" | "model" | "graph" => {
                    if run {
                        self.external_step(step).await?
                    } else {
                        self.results[text(&step["id"])] = json!({"status":"SKIPPED"});
                    }
                }
                _ => {
                    let mut res = json!({"status":"SKIPPED"});
                    if run {
                        res = json!({"status":"COMPLETED"});
                        match kind {
                            "rule" => res["matched"] = json!(self.rule(id, false).await?),
                            "table" => {
                                self.stack.push(id.into());
                                res["signal"] = self
                                    .table(id)
                                    .await
                                    .map_err(|e| self.p.locate(e, "table", id, ""))?;
                                self.stack.pop();
                            }
                            "ruleset" => {
                                self.stack.push(id.into());
                                res["signal"] = self
                                    .ruleset(id)
                                    .await
                                    .map_err(|e| self.p.locate(e, "ruleset", id, ""))?;
                                self.stack.pop();
                            }
                            "pipeline" => {
                                if let Some(child) = Box::pin(self.pipeline(id)).await? {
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
            if let Some(tree) = &mut self.details {
                let status = self.results[text(&step["id"])]["status"]
                    .as_str()
                    .unwrap_or(if run { "COMPLETED" } else { "SKIPPED" });
                tree.set("status", json!(status));
                if kind == "parallel" {
                    let members: Vec<_> = items(&step["parallel"]).iter().map(|m| {
                        json!({"id":m["id"], "kind":step_kind(m).ok(), "status":self.results[text(&m["id"])]["status"]})
                    }).collect();
                    tree.set("members", V::Array(members));
                }
                tree.close();
            }
            if let Some(start) = timer {
                self.timing("step", text(&step["id"]), start);
            }
        }
        if let Some(tree) = &mut self.details {
            tree.open("decision", json!({}));
        }
        let row = self
            .choose(items(&p["decision"]))
            .await?
            .ok_or_else(|| failure("missing default"))?;
        let mut response = row["results"].clone();
        if let Some(v) = response.get_mut("set") {
            *v = self.values(v).await?
        }
        if let Some(intents) = response.get_mut("actions").and_then(V::as_array_mut) {
            for intent in intents {
                intent.as_object_mut().unwrap().remove("to");
                let decl = self.p.get("action", text(&intent["action"]))?;
                if let Some(params) = intent.get_mut("params") {
                    for (key, value) in params.as_object_mut().unwrap() {
                        *value = self.value(value).await?;
                        self.check_action_parameter(decl, key, value)?;
                    }
                }
                if let (Some(to), driver::Driver::Inline(provider)) =
                    (decl["to"].as_str(), &self.provider)
                {
                    provider.validate_action(to, intent)?;
                }
            }
        }
        if let Some(tree) = &mut self.details {
            tree.set("outcome", response["outcome"].clone());
            tree.close();
        }
        Ok(Some(response))
    }
}
#[cfg(test)]
mod tests;
