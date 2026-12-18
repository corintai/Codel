use codel::{Policy, Provider, Record};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

pub const AS_OF: i64 = 1_767_225_600; // 2026-01-01T00:00:00Z

pub fn root(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative)
}
pub fn read(relative: &str) -> Value {
    serde_json::from_slice(&fs::read(root(relative)).unwrap_or_else(|e| panic!("{relative}: {e}")))
        .unwrap()
}
pub fn policy(path: &str) -> Policy {
    Policy::load(&root(path), "registry.yaml", "input-schema.yaml")
        .unwrap_or_else(|e| panic!("{path}: {e}"))
}
/// Round-trip through the wire format so numeric precision and omitted fields matter.
pub fn run(policy: &Policy, facts: Value, provider: &dyn Provider) -> Record {
    let record = policy.record(facts, AS_OF, provider);
    let saved = serde_json::to_vec(&record).unwrap();
    let saved: Record = serde_json::from_slice(&saved).unwrap();
    assert_eq!(policy.replay(&saved).unwrap(), record);
    record
}
pub fn expect(label: &str, record: &Record, expected: &Value) {
    let result = record
        .result
        .as_ref()
        .unwrap_or_else(|e| panic!("{label}: {e}"));
    let diff = codel::compare(result, expected, &Value::Null);
    assert!(
        diff.is_empty(),
        "{label}: {diff:?}\nexpected {expected}\nactual   {result}"
    );
}
pub fn decision(outcome: &str, code: &str, actions: &[&str]) -> Value {
    json!({"outcome":outcome,"reasons":[{"code":code,"visibility":"INTERNAL"}],"actions":actions.iter().map(|a|json!({"action":a})).collect::<Vec<_>>()})
}
pub mod db;
pub fn calls(record: &Record) -> Vec<&str> {
    record
        .observations
        .iter()
        .map(|o| o.call.kind.as_str())
        .collect()
}
