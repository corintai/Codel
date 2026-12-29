//! Optional per-request diagnostics. Never mix wall clock samples into replay.
use super::*;
use std::{sync::Mutex, time::Instant};

#[derive(Default, Serialize)]
struct Counters {
    decisions: u64,
    errors: u64,
    calls: u64,
    feature_hits: u64,
    feature_misses: u64,
    // Non-cumulative microsecond buckets, final slot is overflow.
    latency: BTreeMap<String, [u64; 8]>,
}
const BOUNDS: [u64; 7] = [10, 100, 1_000, 10_000, 100_000, 1_000_000, 10_000_000];
#[derive(Default)]
pub struct Metrics(Mutex<Counters>);
impl Metrics {
    pub fn snapshot(&self) -> V {
        let counts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        json!({"upper_bounds_us":BOUNDS,"counts":*counts})
    }
}
impl Run<'_> {
    pub(super) fn timing(&mut self, kind: &str, id: &str, start: Instant) {
        if let Some(log) = self.diagnostics.as_mut() {
            log.push(json!({"kind":kind,"id":id,"scope":self.stack,"elapsed_us":start.elapsed().as_micros() as u64}));
        }
    }
}
pub fn profile(
    p: &Program,
    provider: &dyn Provider,
    facts: V,
    as_of: i64,
    metrics: &Metrics,
) -> (Record, Vec<V>) {
    collect(p, provider, facts, as_of, metrics, None)
}

/// Include the execution tree in the same evaluation as the timing log.
pub fn profile_detailed(
    p: &Program,
    provider: &dyn Provider,
    facts: V,
    as_of: i64,
    metrics: &Metrics,
) -> (Record, Vec<V>, ExecutionDetails) {
    let mut tree = trace::Tree::default();
    let (record, events) = collect(p, provider, facts, as_of, metrics, Some(&mut tree));
    (record, events, tree.finish())
}

fn collect(
    p: &Program,
    provider: &dyn Provider,
    facts: V,
    as_of: i64,
    metrics: &Metrics,
    tree: Option<&mut trace::Tree>,
) -> (Record, Vec<V>) {
    let start = Instant::now();
    let request = provider.begin_request();
    let mut log = vec![];
    let record = driver::complete(run_policy(
        p,
        driver::Driver::Inline(request.as_deref().unwrap_or(provider)),
        facts,
        as_of,
        ExecutionLimits::default(),
        true,
        true,
        Some((&mut log, tree)),
    ));
    log.push(json!({"kind":"decision","elapsed_us":start.elapsed().as_micros() as u64}));
    let mut counts = metrics.0.lock().unwrap_or_else(|e| e.into_inner());
    counts.decisions += 1;
    counts.errors += u64::from(record.result.is_err());
    counts.calls += record.observations.len() as u64;
    for event in &record.trace {
        if event["data"]
            .as_str()
            .is_some_and(|s| s.starts_with("feature."))
        {
            match text(&event["event"]) {
                "observe" => counts.feature_misses += 1,
                "reuse" => counts.feature_hits += 1,
                _ => (),
            }
        }
    }
    for row in &log {
        if let Some(us) = row["elapsed_us"].as_u64() {
            counts.latency.entry(text(&row["kind"]).into()).or_default()
                [BOUNDS.partition_point(|&b| b < us)] += 1;
        }
    }
    (record, log)
}
