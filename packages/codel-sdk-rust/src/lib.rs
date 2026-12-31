//! Public API for embedded Codel policies. Compilation always precedes execution.
pub mod analysis;
mod analysis_extra;
pub mod backtest;
mod evidence;
pub use evidence::capabilities;
mod inspect;
mod observation;
pub use inspect::UsageIndex;
mod catalog;
pub mod coverage;
mod fixtures;
mod request;
mod response;
pub use response::Execution;
mod verify;
pub use fixtures::Fixtures;
mod engine;
/// Offline language specification bundled with this SDK release.
pub mod spec {
    /// UTF-8 documents keyed by slash-separated paths relative to `spec/`.
    pub const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/files.rs"));

    /// Look up a bundled document, for example `versions.json` or `0.1/overall.md`.
    pub fn get(path: &str) -> Option<&'static str> {
        FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, text)| *text)
    }
}
pub use codel_compiler::{
    decode as decode_source, input as validate_input, prefer_not, quote_yaml_conflicts,
    structured_condition, validate,
};
pub use codel_engine::{
    generate_id, BatchReader, Call, Continuation, ExecutionDetails, ExecutionLimits, IdKind,
    Metrics, Observation, OrderedProvider, Progress, Provider, Record, StaticList, Unbound,
    WindowBounds,
};
pub use codel_lang::{
    err, strict_json, Error, FeatureQuery, Result, Window, WindowUnit, V as Value,
};
use codel_lang::{items, json, service_target};
pub use engine::{
    CompilationCache, Engine, EngineBuilder, ReloadConfig, ReloadError, ReloadMode, ReloadStatus,
    Snapshot,
};
use std::{collections::BTreeMap, path::Path, sync::Arc};
// Poll every outstanding host future, preserving input order even if replies race.
async fn join_calls<F: std::future::Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut pending: Vec<_> = futures.map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        let mut ready = true;
        for (f, reply) in &mut pending {
            if reply.is_none() {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => *reply = Some(v),
                    std::task::Poll::Pending => ready = false,
                }
            }
        }
        if ready {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    pending.into_iter().map(|(_, v)| v.unwrap()).collect()
}
/// Product release metadata. Build zero denotes an unreleased checkout.
pub const VERSION_JSON: &str = include_str!("../version.json");

#[cfg(feature = "runtime")]
pub use codel_runtime::{
    config_env_key, resolve_config_value, Capability, CommittedDeliveries, ManagedList, Proofs,
    QueryTrace, ResourceCatalog, ResourceConfig, Runtime, RuntimeContext, RuntimeHome,
    RuntimeRecord,
};

#[cfg(feature = "runtime")]
mod policy_repository;
#[cfg(feature = "runtime")]
mod policy_workspace;
#[cfg(feature = "runtime")]
pub use policy_repository::{PolicyRepository, PolicySetPaths};
#[cfg(feature = "runtime")]
pub use policy_workspace::PolicyWorkspace;
#[cfg(feature = "runtime")]
mod repository;
#[cfg(feature = "runtime")]
pub use repository::Repository;

#[derive(Clone, Debug)]
pub struct Policy(
    Arc<codel_lang::Program>,
    // Rebinding must start from the original declarations, before inferred
    // State types, list modes and other catalog-specific data were installed.
    #[cfg(feature = "runtime")] Option<Arc<codel_lang::Program>>,
);
/// Discover the import graph with recoverable punctuation quoted in memory.
pub fn resolve_for_format(root: &Path, entry: &str) -> Result<BTreeMap<String, String>> {
    let mut originals = BTreeMap::new();
    codel_compiler::resolve(&[entry], |name| {
        let src = codel_compiler::read(root, name)?;
        let repaired = quote_yaml_conflicts(&src).unwrap_or_else(|| src.clone());
        originals.insert(name.to_owned(), src);
        Ok(repaired)
    })?;
    Ok(originals)
}
pub fn resolve(root: &Path, entry: &str) -> Result<Value> {
    let g = codel_compiler::resolve(&[entry], |x| codel_compiler::read(root, x))?;
    Ok(json!({"files":g.files,"registry":g.program.registry,"resources":g.program.resources}))
}
impl Policy {
    fn compiled(program: codel_lang::Program) -> Self {
        Self(
            Arc::new(program),
            #[cfg(feature = "runtime")]
            None,
        )
    }

    // A new deployment must validate the source, without declarations inferred
    // from a previously applied offline snapshot.
    #[cfg(feature = "runtime")]
    fn original(&self) -> &Arc<codel_lang::Program> {
        self.1.as_ref().unwrap_or(&self.0)
    }

    /// Load a trusted resource file and validate the policy requirements.
    #[cfg(feature = "runtime")]
    pub fn runtime(&self, path: &Path) -> Result<Runtime> {
        let runtime = Runtime::load(path)?;
        self.check_runtime(&runtime)?;
        Ok(runtime)
    }
    #[cfg(feature = "runtime")]
    pub fn check_runtime(&self, runtime: &Runtime) -> Result<()> {
        runtime.check(self.original(), &self.requirements())
    }
    /// Check only resources reachable from a selected pipeline. Runtime calls
    /// still enforce their own grants and connector availability independently.
    #[cfg(feature = "runtime")]
    pub fn check_pipeline_runtime(&self, runtime: &Runtime, pipeline: &str) -> Result<()> {
        self.original().get("pipeline", pipeline)?;
        let usage = self.usage_index();
        let root = format!("pipeline.{pipeline}");
        let mut required = self.requirements();
        required.retain(|(kind, id), _| usage.impact(&format!("{kind}.{id}")).contains(&root));
        runtime.check_selected(self.original(), &required)
    }

    /// Offline logical compatibility check, independent of live activation.
    #[cfg(feature = "runtime")]
    pub fn check_catalog(&self, catalog: &ResourceCatalog) -> Result<()> {
        catalog.check(self.original(), &self.requirements())
    }

    /// Resolve trusted types for an offline run without mutating the cached policy.
    #[cfg(feature = "runtime")]
    pub fn with_catalog(&self, catalog: &ResourceCatalog) -> Result<Self> {
        let original = self.original();
        let p = catalog.bind_program(original)?;
        Ok(Self(Arc::new(p), Some(original.clone())))
    }

    /// Whether evaluation (excluding optional Action delivery) requires providers.
    pub fn needs_resources(&self) -> bool {
        self.requirements().keys().any(|(kind, id)| {
            kind != "feature"
                || self
                    .0
                    .get(kind, id)
                    .is_ok_and(|d| d["enabled"] != false && d["type"] != "EXPRESSION")
        })
    }
    /// Evaluate once and deliver via a durable runtime journal. Inspect `complete`
    /// and the individual dispatch receipts even on a successful decision.
    #[cfg(feature = "runtime")]
    pub fn dispatch<'a>(
        &self,
        facts: Value,
        as_of: i64,
        runtime: &Runtime,
        request_id: impl Into<Option<&'a str>>,
        journal: &Path,
    ) -> Result<Value> {
        self.dispatch_at(
            facts,
            as_of,
            std::time::SystemTime::now(),
            runtime,
            request_id,
            journal,
        )
    }

    /// Use the host's request start instant when initialization can cross a UTC second.
    #[cfg(feature = "runtime")]
    pub fn dispatch_at<'a>(
        &self,
        facts: Value,
        as_of: i64,
        started: std::time::SystemTime,
        runtime: &Runtime,
        request_id: impl Into<Option<&'a str>>,
        journal: &Path,
    ) -> Result<Value> {
        self.check_runtime(runtime)?;
        runtime.dispatch_actions_at(self.original(), facts, as_of, started, request_id, journal)
    }
    /// Deliver once per journal, keyed by the host request ID or standalone execution ID.
    #[cfg(feature = "runtime")]
    pub fn dispatch_committed<'a>(
        &self,
        runtime: &Runtime,
        decision: &Value,
        request_id: impl Into<Option<&'a str>>,
        execution_id: &str,
        journal: &Path,
    ) -> Result<Value> {
        runtime.dispatch_committed(self.original(), decision, request_id, execution_id, journal)
    }
    /// Allocate delivery IDs once. Keep the plan and call `send` again on retry.
    #[cfg(feature = "runtime")]
    pub fn plan_committed_actions<'a>(
        &self,
        runtime: &'a Runtime,
        decision: &'a Value,
        execution_id: &'a str,
        request_id: Option<&'a str>,
    ) -> Result<CommittedDeliveries<'a>> {
        runtime.plan_committed_actions(self.original(), decision, execution_id, request_id)
    }

    /// Send a committed host result once with fresh delivery IDs.
    /// For retries use `plan_committed_actions` or journaled `dispatch`.
    #[cfg(feature = "runtime")]
    pub async fn deliver_committed_actions(
        &self,
        runtime: &Runtime,
        decision: &Value,
        execution_id: &str,
        request_id: Option<&str>,
    ) -> Result<()> {
        runtime
            .deliver_committed_actions(self.original(), decision, execution_id, request_id)
            .await
    }

    /// Plan routes for an offline result. No provider is opened or invoked.
    #[cfg(feature = "runtime")]
    pub fn simulate_actions(&self, resources: &Path, decision: &Value) -> Result<Value> {
        ResourceConfig::simulate_actions(resources, self.original(), decision)
    }
    /// Plan routes from a validated resource configuration without opening providers.
    #[cfg(feature = "runtime")]
    pub fn simulate_bound_actions(
        &self,
        resources: &ResourceConfig,
        decision: &Value,
    ) -> Result<Value> {
        resources.simulate_bound_actions(self.original(), decision)
    }
    /// Locate the unique entry in a policy repository.
    pub fn repository_entry(root: &Path) -> Result<&'static str> {
        let mut found = None;
        for name in ["registry.yaml", "registry.yml", "registry.cdl"] {
            match root.join(name).symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(m) if m.is_file() && found.is_none() => found = Some(name),
                _ => return Err(err("E_INVALID_IMPORT", "one regular Registry required")),
            }
        }
        found.ok_or_else(|| err("E_INVALID_IMPORT", "missing Registry"))
    }
    pub fn load_repository(root: &Path) -> Result<Self> {
        Self::load(root, Self::repository_entry(root)?, "input-schema.yaml")
    }
    pub fn load(root: &Path, entry: &str, input: &str) -> Result<Self> {
        let contract = codel_compiler::read(root, input)?;
        Self::compile(&[entry], &contract, |x| codel_compiler::read(root, x))
    }
    pub fn compile(
        entries: &[&str],
        input: &str,
        source: impl Fn(&str) -> Result<String>,
    ) -> Result<Self> {
        codel_compiler::compile(entries, input, source).map(Self::compiled)
    }
    pub fn from_sources(
        entries: &[&str],
        input: &str,
        sources: &BTreeMap<String, String>,
    ) -> Result<Self> {
        Self::compile(entries, input, |name| {
            sources
                .get(name)
                .cloned()
                .ok_or_else(|| err("E_INVALID_IMPORT", name).stage("resolve"))
        })
    }
    /// Logical query before deployment-specific SQL lowering.
    pub fn feature_query(&self, id: &str) -> Option<&FeatureQuery> {
        self.0.queries.get(id).map(AsRef::as_ref)
    }

    /// Immutable, resolved declarations for deployment checks and editor tooling.
    pub fn resources(&self, kind: &str) -> impl Iterator<Item = (&String, &Value)> {
        self.0.all(kind)
    }

    /// External references in compiled expressions and executable steps.
    /// A declared but unused data source does not force a host binding.
    pub fn requirements(&self) -> BTreeMap<(String, String), bool> {
        self.0.requirements()
    }
    pub fn registry(&self) -> &[Value] {
        items(&self.0.registry)
    }
    /// Advisory findings for this compiled revision. No policy source is rewritten.
    pub fn warnings(&self) -> &[Value] {
        &self.0.warnings
    }
    /// Read the compiled predicates of a decision table for diagnostics.
    pub fn table_rows(&self, id: &str) -> Option<&[Value]> {
        self.0.table_rows.get(id).map(Vec::as_slice)
    }
    /// Compare simple ordered thresholds without guessing at compound predicates.
    /// The returned indices are covered by an earlier bound on the same value.
    pub fn shadowed_thresholds(&self, rows: &[Value]) -> Vec<usize> {
        use codel_lang::{
            Expression as E,
            Operator::{Ge, Gt, Le, Lt},
        };
        let mut bounds = BTreeMap::new();
        let mut shadowed = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let Some(E::Binary(l, op @ (Lt | Le | Gt | Ge), r)) =
                row["when"].as_str().and_then(|s| self.0.expressions.get(s))
            else {
                continue;
            };
            let (E::FieldAccess(path), E::Literal(value)) = (&**l, &**r) else {
                continue;
            };
            let Some(n) = value.as_f64() else { continue };
            let upper = matches!(op, Lt | Le);
            let bound = if upper { n } else { -n };
            let inclusive = matches!(op, Le | Ge);
            let key = (path, upper);
            if let Some(&(previous, closed)) = bounds.get(&key) {
                if bound < previous || (bound == previous && (closed || !inclusive)) {
                    shadowed.push(i);
                    continue;
                }
            }
            bounds.insert(key, (bound, inclusive));
        }
        shadowed
    }
    /// Conclusion rows excluded even by the widest possible local score
    /// interval. Rule dependencies can narrow this interval further.
    pub fn impossible_score_rows(&self, id: &str) -> Vec<usize> {
        use codel_lang::{text, Expression as E, Operator as Op, UnaryOperator};
        let Ok(set) = self.0.get("ruleset", id) else {
            return Vec::new();
        };
        let (mut min, mut max) = (0i64, 0i64);
        for name in items(&set["rules"]) {
            let score = self.0.resources["rule"][text(name)]["score"]
                .as_i64()
                .unwrap_or(0);
            min += score.min(0);
            max += score.max(0);
        }
        let lo = min.max(i32::MIN as i64) as f64;
        let hi = max.min(i32::MAX as i64) as f64;
        items(&set["conclusion"])
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let E::Binary(l, op, r) = self.0.expressions.get(row["when"].as_str()?)? else {
                    return None;
                };
                let (x, y, reverse) = if matches!(**l, E::FieldAccess(_)) {
                    (&**l, &**r, false)
                } else {
                    (&**r, &**l, true)
                };
                if !matches!(x, E::FieldAccess(path) if path == &["total_score"]) {
                    return None;
                }
                let n = match y {
                    E::Literal(v) => v.as_f64()?,
                    E::Unary(UnaryOperator::Negate, inner) => {
                        let E::Literal(v) = &**inner else { return None };
                        -v.as_f64()?
                    }
                    _ => return None,
                };
                let impossible = match (op, reverse) {
                    (Op::Ge, false) | (Op::Le, true) => hi < n,
                    (Op::Gt, false) | (Op::Lt, true) => hi <= n,
                    (Op::Le, false) | (Op::Ge, true) => lo > n,
                    (Op::Lt, false) | (Op::Gt, true) => lo >= n,
                    (Op::Eq, _) => n < lo || n > hi || n.fract() != 0.0,
                    (Op::Ne, _) => lo == hi && n == lo,
                    _ => false,
                };
                impossible.then_some(i)
            })
            .collect()
    }

    pub fn revision(&self) -> &str {
        &self.0.revision
    }
    /// Run until the first host call or a terminal result, without using a runtime.
    pub fn start(
        &self,
        facts: Value,
        as_of: i64,
        limits: ExecutionLimits,
        record: bool,
    ) -> Progress {
        codel_engine::start(self.0.clone(), facts, as_of, limits, record)
    }
    /// Await the host without retaining a thread. Drop the future to stop issuing calls.
    pub async fn execute_with_async_provider<F, Fut>(
        &self,
        facts: Value,
        as_of: i64,
        mut provider: F,
    ) -> Result<Value>
    where
        F: FnMut(Call) -> Fut,
        Fut: std::future::Future<Output = Result<Value>>,
    {
        let mut progress = self.start(facts, as_of, ExecutionLimits::default(), false);
        loop {
            progress = match progress {
                Progress::Pending(call, next) => {
                    let others = next.siblings();
                    if others.is_empty() {
                        next.resume(provider(call).await)
                    } else {
                        let calls = std::iter::once(call).chain(others);
                        next.resume_batch(join_calls(calls.map(&mut provider)).await)?
                    }
                }
                Progress::Complete(record) => return record.result,
            };
        }
    }
    /// Bound a whole request on a Tokio runtime with time enabled. Provider
    /// waits observe the shorter deadline. CPU work stops at yield boundaries.
    #[cfg(feature = "tokio")]
    pub async fn execute_until<F, Fut>(
        &self,
        facts: Value,
        as_of: i64,
        deadline: tokio::time::Instant,
        mut provider: F,
    ) -> Result<Value>
    where
        F: FnMut(Call) -> Fut,
        Fut: std::future::Future<Output = Result<Value>>,
    {
        use tokio::time::{timeout_at, Instant};
        let expired = || err("E_EXECUTION_LIMIT", "request deadline exceeded").stage("execute");
        if Instant::now() >= deadline {
            return Err(expired());
        }
        let mut step = self.start(facts, as_of, ExecutionLimits::default(), false);
        loop {
            let (call, next) = match step {
                Progress::Complete(record) => return record.result,
                Progress::Pending(call, next) => (call, next),
            };
            let now = Instant::now();
            if now >= deadline {
                return Err(expired());
            }
            let calls = std::iter::once(call).chain(next.siblings());
            let waits = calls.map(|call| {
                let commit = call.kind == "commit";
                let fut = provider(call);
                async move {
                    match timeout_at(deadline, fut).await {
                        Ok(reply) => Ok(reply),
                        Err(_) if commit => Err(err(
                            "E_STATE_COMMIT",
                            "deadline exceeded, commit outcome unknown",
                        )
                        .stage("execute")),
                        Err(_) => Err(expired()),
                    }
                }
            });
            let replies = join_calls(waits)
                .await
                .into_iter()
                .collect::<Result<Vec<_>>>()?;
            step = next.resume_batch(replies)?;
        }
    }
    /// Gather the next read or read group from each independent request. The host may
    /// dispatch a round concurrently, returning one reply per call in order.
    pub async fn execute_read_batch<F, Fut>(
        &self,
        requests: Vec<Value>,
        as_of: i64,
        mut provider: F,
    ) -> Result<Vec<Result<Value>>>
    where
        F: FnMut(Vec<Call>) -> Fut,
        Fut: std::future::Future<Output = Vec<Result<Value>>>,
    {
        // Refuse write-capable policies before issuing even the first read.
        for (_, pipeline) in self.resources("pipeline") {
            for step in items(&pipeline["step"]) {
                let writes = if step.get("service").is_some() {
                    let (name, operation) = service_target(step)?;
                    self.0.get("service", name)?["operations"][operation]["parallel"] != true
                } else {
                    step.get("state").is_some()
                };
                if writes {
                    return Err(err(
                        "E_SDK",
                        "read batch excludes State writes and Service calls without a parallel read requirement",
                    ));
                }
            }
        }
        let mut completed: Vec<_> = (0..requests.len()).map(|_| None).collect();
        let mut active: Vec<_> = requests
            .into_iter()
            .map(|v| self.start(v, as_of, ExecutionLimits::default(), false))
            .enumerate()
            .collect();
        while !active.is_empty() {
            let mut calls = Vec::new();
            let mut waiting = Vec::new();
            for (index, step) in active.drain(..) {
                match step {
                    Progress::Complete(record) => completed[index] = Some(record.result),
                    Progress::Pending(call, next) => {
                        calls.push(call);
                        let siblings = next.siblings();
                        waiting.push((index, next, 1 + siblings.len()));
                        calls.extend(siblings);
                    }
                }
            }
            if calls.is_empty() {
                break;
            }
            let count = calls.len();
            let replies = provider(calls).await;
            if replies.len() != count {
                return Err(err("E_SDK", "wrong number of provider replies"));
            }
            let mut replies = replies.into_iter();
            for (index, next, n) in waiting {
                active.push((
                    index,
                    next.resume_batch(replies.by_ref().take(n).collect())?,
                ));
            }
        }
        Ok(completed.into_iter().map(Option::unwrap).collect())
    }
    /// Timings are deliberately outside the deterministic replay record.
    pub fn profile(
        &self,
        facts: Value,
        as_of: i64,
        provider: &dyn Provider,
        metrics: &Metrics,
    ) -> (Record, Vec<Value>) {
        codel_engine::profile(&self.0, provider, facts, as_of, metrics)
    }
    /// Profile once, including the selected pipeline and its nested conditions.
    pub fn profile_detailed(
        &self,
        facts: Value,
        as_of: i64,
        provider: &dyn Provider,
        metrics: &Metrics,
    ) -> (Record, Vec<Value>, ExecutionDetails) {
        codel_engine::profile_detailed(&self.0, provider, facts, as_of, metrics)
    }
    /// Offline evaluation. Only exact recorded calls, in order, may supply data.
    /// A candidate may skip calls. An unrecorded call invalidates the comparison
    /// even if a policy fallback would otherwise hide it.
    pub fn simulate(
        &self,
        facts: Value,
        as_of: i64,
        limits: ExecutionLimits,
        observations: &[Observation],
        trace: bool,
    ) -> Result<Record> {
        self.with_observations(observations, |provider| {
            self.record_with(facts, as_of, provider, limits, trace)
        })
    }

    /// Collect condition operands without touching live resources or writing State.
    pub fn profile_observations(
        &self,
        facts: Value,
        as_of: i64,
        observations: &[Observation],
        metrics: &Metrics,
    ) -> Result<(Record, Vec<Value>, ExecutionDetails)> {
        self.with_observations(observations, |provider| {
            self.profile_detailed(facts, as_of, provider, metrics)
        })
    }

    fn with_observations<T>(
        &self,
        observations: &[Observation],
        evaluate: impl FnOnce(&dyn Provider) -> T,
    ) -> Result<T> {
        let cursor = std::sync::Mutex::new(observations.iter());
        let missing = std::sync::OnceLock::new();
        let provider = |call: &Call| {
            let mut iter = cursor.lock().expect("offline cursor");
            match iter.find(|o| self.resolve_observation(o, false).as_ref() == call) {
                Some(o) => o.response.clone(),
                None => Err(missing
                    .get_or_init(|| {
                        err(
                            "E_INCOMPARABLE",
                            format!("unrecorded {} {}", call.kind, call.id),
                        )
                        .stage("execute")
                    })
                    .clone()),
            }
        };
        struct Tape<'a, F>(&'a [Observation], F);
        impl<F: Fn(&Call) -> Result<Value> + Send + Sync> Provider for Tape<'_, F> {
            fn recorded_observations(&self) -> &[Observation] {
                self.0
            }
            fn call(&self, call: &Call) -> Result<Value> {
                (self.1)(call)
            }
            fn parallel(&self, calls: &[Call]) -> Vec<Result<Value>> {
                calls.iter().map(&self.1).collect()
            }
        }
        let result = evaluate(&Tape(observations, provider));
        missing.into_inner().map_or(Ok(result), Err)
    }
    /// Verify the baseline before evaluating a different revision without live I/O.
    pub fn compare_record(&self, candidate: &Policy, record: &Record) -> Result<Record> {
        self.replay(record)?;
        if candidate.0.catalog_revision != self.0.catalog_revision {
            return Err(err(
                "E_INCOMPARABLE",
                "baseline and candidate require the same Catalog revision",
            ));
        }
        candidate.simulate_tape(record, &self.resolved_record(record).observations, false)
    }
    /// Pass the business object described by the input schema directly.
    /// Its fields are available as `facts.*` without an envelope or a required routing key.
    pub fn execute(&self, facts: Value, as_of: i64, provider: &dyn Provider) -> Result<Value> {
        codel_engine::execute(&self.0, provider, facts, as_of, false).result
    }
    fn execute_model_batches(
        &self,
        requests: Vec<Value>,
        as_of: i64,
        reader: &BatchReader<'_>,
    ) -> Result<Vec<Value>> {
        use std::{
            future::{ready, Future},
            task::{Context, Poll, Waker},
        };
        let mut requests = requests.into_iter();
        let mut results = Vec::with_capacity(requests.len());
        while requests.len() != 0 {
            let rows = requests.by_ref().take(128).collect();
            // All calls in this synchronous adapter resolve immediately, including
            // when the embedding caller already owns a Tokio runtime.
            let round = self.execute_read_batch(rows, as_of, |calls| ready(reader(&calls)));
            let Poll::Ready(batch) =
                std::pin::pin!(round).poll(&mut Context::from_waker(Waker::noop()))
            else {
                return Err(err("E_SDK", "unexpected asynchronous provider"));
            };
            for item in batch? {
                results.push(item.map_err(|mut error| {
                    error.message = format!("batch[{}] {}", results.len(), error.message);
                    error
                })?);
            }
        }
        Ok(results)
    }
    /// Return results in order. Read-only model calls may share one HTTP batch.
    /// Stateful and Service policies execute sequentially, preserving earlier commits.
    pub fn execute_batch(
        &self,
        requests: Vec<Value>,
        as_of: i64,
        provider: &dyn Provider,
    ) -> Result<Vec<Value>> {
        if requests.len() > 1 {
            if let Some(reader) = provider.model_batch_reader() {
                let required = self.requirements();
                if required.keys().any(|(kind, _)| kind == "model")
                    && required
                        .keys()
                        .all(|(kind, _)| !matches!(kind.as_str(), "state" | "service"))
                {
                    if let Some(program) = provider.bound_program(&self.0)? {
                        let mut bound = self.clone();
                        bound.0 = program;
                        return bound.execute_model_batches(requests, as_of, &reader);
                    }
                    return self.execute_model_batches(requests, as_of, &reader);
                }
            }
        }
        let batch = provider.begin_request();
        let provider = batch.as_deref().unwrap_or(provider);
        requests
            .into_iter()
            .enumerate()
            .map(|(index, facts)| {
                self.execute(facts, as_of, provider).map_err(|mut error| {
                    error.message = format!("batch[{index}] {}", error.message);
                    error
                })
            })
            .collect()
    }
    /// Offload the synchronous engine to the current Tokio blocking pool.
    #[cfg(feature = "tokio")]
    pub async fn execute_async(
        &self,
        facts: Value,
        as_of: i64,
        provider: Arc<dyn Provider>,
    ) -> Result<Value> {
        let policy = self.clone();
        tokio::runtime::Handle::try_current()
            .map_err(|_| err("E_SDK", "Tokio runtime required"))?
            .spawn_blocking(move || policy.execute(facts, as_of, provider.as_ref()))
            .await
            .map_err(|_| err("E_SDK", "evaluation task failed"))?
    }
    pub fn record(&self, facts: Value, as_of: i64, provider: &dyn Provider) -> Record {
        codel_engine::execute(&self.0, provider, facts, as_of, true)
    }
    /// Record a decision plus the verified source metadata for each protected feature.
    #[cfg(feature = "runtime")]
    pub fn record_runtime(&self, facts: Value, as_of: i64, runtime: &Runtime) -> RuntimeRecord {
        let proofs = Proofs::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let record = codel_engine::execute(
            self.original(),
            &runtime.evaluation(std::time::SystemTime::now(), deadline, Some(&proofs)),
            facts,
            as_of,
            true,
        );
        runtime.attach_evidence(record, proofs.into_inner().expect("exclusive evidence"))
    }
    /// Verify the decision offline before contacting only the recorded HTTP models.
    #[cfg(feature = "runtime")]
    pub fn reverify_models(
        &self,
        runtime: &Runtime,
        saved: &RuntimeRecord,
        atol: f64,
        rtol: f64,
    ) -> Result<usize> {
        self.replay(&saved.record)?;
        runtime.reverify_models(saved, atol, rtol)
    }
    /// Capture events, conditions and features starting at the selected Pipeline guard.
    /// The returned record remains untraced for deterministic replay.
    pub fn record_detailed(
        &self,
        facts: Value,
        as_of: i64,
        provider: &dyn Provider,
    ) -> (Record, ExecutionDetails) {
        codel_engine::record_detailed(&self.0, provider, facts, as_of)
    }
    /// Capture provider observations for deterministic replay, optionally with step events.
    pub fn record_with(
        &self,
        facts: Value,
        as_of: i64,
        provider: &dyn Provider,
        limits: ExecutionLimits,
        trace: bool,
    ) -> Record {
        codel_engine::execute_with(&self.0, provider, facts, as_of, limits, true, trace)
    }
    pub fn replay(&self, record: &Record) -> Result<Record> {
        let resolved = self.resolved_record(record);
        let mut actual = codel_engine::replay(&self.0, &resolved)?;
        // Replay validates against the projected identity, but returns the
        // original wire representation to preserve existing evidence digests.
        if matches!(resolved, std::borrow::Cow::Owned(_)) {
            for (row, original) in actual.observations.iter_mut().zip(&record.observations) {
                row.call.clone_from(&original.call);
            }
        }
        Ok(actual)
    }
}
// A JSON integer can match its NUMBER representation. Avoid converting
// two distinct large integers to the same rounded floating-point value.
/// Compare JSON using the numeric equivalence rules for Codel expected values.
pub fn same_value(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (Value::Array(xs), Value::Array(ys)) => {
            return xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same_value(x, y));
        }
        (Value::Object(xs), Value::Object(ys)) => {
            return xs.len() == ys.len()
                && xs
                    .iter()
                    .all(|(key, x)| ys.get(key).is_some_and(|y| same_value(x, y)));
        }
        _ => {}
    }
    let (number, integer) = if a.is_f64() { (a, b) } else { (b, a) };
    number.is_f64()
        && integer.as_i64().is_some_and(|n| {
            n.unsigned_abs() <= codel_lang::MAX_INT as u64 && number.as_f64() == Some(n as f64)
        })
}

/// Compare a trusted, unfiltered entry decision with an example fixture.
/// State assertions are supplied separately from the committed test store.
pub fn compare(actual: &Value, expected: &Value, state: &Value) -> Vec<String> {
    let mut diff: Vec<String> = codel_lang::pairs(expected)
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "outcome" | "reasons" | "actions" | "set" | "state_after"
            )
        })
        .map(|(key, _)| format!("unknown expected field /{key}"))
        .collect();
    if actual["outcome"] != expected["outcome"] || !expected["outcome"].is_string() {
        diff.push("outcome".into())
    }
    for key in ["reasons", "actions"] {
        if items(&actual[key]) != items(&expected[key])
            || expected.get(key).is_some_and(|v| !v.is_array())
        {
            diff.push(key.into())
        }
    }
    let fields = json!({});
    let a = actual.get("set").unwrap_or(&fields);
    let b = expected.get("set").unwrap_or(&fields);
    if !a.is_object()
        || !b.is_object()
        || a.as_object().unwrap().len() != b.as_object().unwrap().len()
        || codel_lang::pairs(b).any(|(k, x)| a.get(k).is_none_or(|v| !same_value(x, v)))
    {
        diff.push("set".into())
    }
    if let Some(map) = expected.get("state_after") {
        // An omitted state_after skips the check. An explicit empty map
        // asserts no writes were committed. A nonempty map checks named keys.
        if !map.is_object()
            || (map.as_object().is_some_and(|m| m.is_empty())
                && state.as_object().is_some_and(|s| !s.is_empty()))
            || codel_lang::pairs(map)
                .any(|(id, v)| state.get(id).is_none_or(|actual| !same_value(v, actual)))
        {
            diff.push("state_after".into())
        }
    }
    diff
}

/// Read a policy source using the same path and size rules as the compiler.
pub use codel_compiler::read as read_source;

#[derive(Debug, Default)]
pub struct SourceCheck {
    pub linked: bool,
    pub policy: Option<Policy>,
}
/// Check editor documents individually and, when a Registry is present, link
/// the selected graph. Supplying the input contract adds full compilation.
pub fn check_sources(
    sources: &BTreeMap<String, String>,
    input: Option<&str>,
) -> Result<SourceCheck> {
    let mut entries = Vec::new();
    if let Some(input) = input {
        validate_input(input)?;
    }
    for (name, src) in sources {
        if !codel_compiler::label(name) {
            return Err(err("E_INVALID_IMPORT", "invalid source label").at(name, ""));
        }
        let docs = validate(src).map_err(|mut e| {
            e.source = name.clone();
            e
        })?;
        if docs.iter().any(|d| d.get("registry").is_some()) {
            entries.push(name.as_str())
        }
    }
    if entries.is_empty() {
        return Ok(SourceCheck::default());
    }
    if let Some(input) = input {
        return Ok(SourceCheck {
            linked: true,
            policy: Some(Policy::from_sources(&entries, input, sources)?),
        });
    }
    codel_compiler::resolve(&entries, |name| {
        sources
            .get(name)
            .cloned()
            .ok_or_else(|| err("E_INVALID_IMPORT", name).stage("resolve"))
    })?;
    Ok(SourceCheck {
        linked: true,
        policy: None,
    })
}

#[cfg(all(test, feature = "tokio"))]
#[test]
fn async_and_batch_share_the_compiled_policy() {
    let p = Policy::load(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/policies/risk"),
        "registry.yaml",
        "input-schema.yaml",
    )
    .unwrap();
    let facts = json!({"operation":"credit.rate","grade":"B","term_months":24});
    let results = p
        .execute_batch(vec![facts.clone(), facts.clone()], 0, &Unbound)
        .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let single = rt
        .block_on(p.execute_async(facts, 0, Arc::new(Unbound)))
        .unwrap();
    assert_eq!(results, vec![single.clone(), single]);
}
