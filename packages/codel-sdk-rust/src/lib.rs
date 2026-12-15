//! Public API for embedded Codel policies. Compilation always precedes execution.
pub use codel_compiler::{decode as decode_source, input as validate_input, validate};
pub use codel_engine::{Call, ExecutionLimits, Observation, Provider, Record, StaticList, Unbound};
pub use codel_lang::{err, Error, Result, V as Value};
use codel_lang::{items, json};
use std::{collections::BTreeMap, path::Path, sync::Arc};
/// Product release metadata. Build zero denotes an unreleased checkout.
pub const VERSION_JSON: &str = include_str!("../version.json");

#[derive(Clone, Debug)]
pub struct Policy(Arc<codel_lang::Program>);
pub fn resolve(root: &Path, entry: &str) -> Result<Value> {
    let g = codel_compiler::resolve(&[entry], |x| codel_compiler::read(root, x))?;
    Ok(json!({"files":g.files,"registry":g.program.registry,"resources":g.program.resources}))
}
impl Policy {
    pub fn load(root: &Path, entry: &str, input: &str) -> Result<Self> {
        let contract = codel_compiler::read(root, input)?;
        Self::compile(&[entry], &contract, |x| codel_compiler::read(root, x))
    }
    pub fn compile(
        entries: &[&str],
        input: &str,
        source: impl Fn(&str) -> Result<String>,
    ) -> Result<Self> {
        codel_compiler::compile(entries, input, source).map(|p| Self(Arc::new(p)))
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
    /// Immutable, resolved declarations for deployment checks and editor tooling.
    pub fn resources(&self, kind: &str) -> impl Iterator<Item = (&String, &Value)> {
        self.0.all(kind)
    }

    /// External references in compiled expressions and executable steps.
    /// A declared but unused data source does not force a host binding.
    pub fn requirements(&self) -> BTreeMap<(String, String), bool> {
        use codel_lang::{text, Expression::*};
        let mut refs = BTreeMap::new();
        let mut queue: Vec<_> = self.0.expressions.values().collect();
        while let Some(expr) = queue.pop() {
            match expr {
                FieldAccess(path) if path.len() >= 2 => {
                    let kind = path[0].as_str();
                    if matches!(
                        kind,
                        "feature" | "list" | "state" | "model" | "graph" | "content"
                    ) {
                        let id = if kind == "list" {
                            path[1..].join(".")
                        } else {
                            path[1].clone()
                        };
                        refs.insert((kind.to_string(), id), false);
                    }
                }
                Binary(a, _, b) => {
                    queue.push(a);
                    queue.push(b);
                }
                Unary(_, a) => queue.push(a),
                Call(_, args) => queue.extend(args),
                _ => {}
            }
        }
        for deps in self.0.dependencies.values() {
            for id in deps {
                refs.insert(("feature".into(), id.clone()), false);
            }
        }
        for (_, p) in self.resources("pipeline") {
            for row in items(&p["steps"]) {
                let step = &row["step"];
                let kind = text(&step["type"]);
                if matches!(kind, "state" | "service") {
                    refs.insert(
                        (kind.to_owned(), text(&step[kind]).to_owned()),
                        kind == "state",
                    );
                }
            }
        }
        refs
    }
    pub fn registry(&self) -> &[Value] {
        items(&self.0.registry)
    }
    pub fn revision(&self) -> &str {
        &self.0.revision
    }
    pub fn execute(&self, facts: Value, as_of: i64, provider: &dyn Provider) -> Result<Value> {
        codel_engine::execute(&self.0, provider, facts, as_of, false).result
    }
    /// Execute in order with independent request state. Earlier commits survive a later error.
    pub fn execute_batch(
        &self,
        requests: Vec<Value>,
        as_of: i64,
        provider: &dyn Provider,
    ) -> Result<Vec<Value>> {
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
        codel_engine::replay(&self.0, record)
    }
}
/// Compare a trusted, unfiltered entry decision with an example fixture.
/// State assertions are supplied separately from the committed test store.
pub fn compare(actual: &Value, expected: &Value, state: &Value) -> Vec<String> {
    let mut diff = vec![];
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
    fn same(a: &Value, b: &Value) -> bool {
        a == b || (a.is_number() && b.is_number() && a.as_f64() == b.as_f64())
    }
    let fields = json!({});
    let a = actual.get("set").unwrap_or(&fields);
    let b = expected.get("set").unwrap_or(&fields);
    if !a.is_object()
        || !b.is_object()
        || a.as_object().unwrap().len() != b.as_object().unwrap().len()
        || codel_lang::pairs(b).any(|(k, x)| a.get(k).is_none_or(|v| !same(x, v)))
    {
        diff.push("set".into())
    }
    if let Some(map) = expected.get("state_after") {
        if !map.is_object()
            || codel_lang::pairs(map)
                .any(|(id, v)| state.get(id).is_none_or(|actual| !same(v, actual)))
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
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/risk/risk-pricing"),
        "registry.yaml",
        "input-schema.yaml",
    )
    .unwrap();
    let facts = json!({"operation":"credit.quote","grade":"B","term_months":24});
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
