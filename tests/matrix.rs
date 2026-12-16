use crate::support::*;
use codel::Unbound;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    changes: Value,
    expected: Value,
}

fn overlay(base: &mut Value, changes: &Value) {
    if let Some(fields) = changes.as_object() {
        for (key, value) in fields {
            let slot = base
                .get_mut(key)
                .unwrap_or_else(|| panic!("unknown override {key}"));
            overlay(slot, value)
        }
    } else {
        *base = changes.clone()
    }
}

fn suite(domain: &str) {
    let cases: BTreeMap<String, Vec<Case>> =
        serde_json::from_value(read(&format!("data/{domain}.json"))).unwrap();
    let covered: BTreeSet<_> = cases.keys().cloned().collect();
    let examples: BTreeSet<_> = std::fs::read_dir(root(&format!("../examples/{domain}")))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("registry.yaml").is_file())
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
        .filter(|name| !(domain == "agent-governance" && name == "knowledge-ingestion"))
        .collect();
    assert_eq!(
        covered, examples,
        "every pure policy in {domain} needs boundary cases"
    );
    for (scenario, rows) in cases {
        let dir = format!("../examples/{domain}/{scenario}");
        let policy = policy(&dir);
        let input = if scenario == "payment" {
            "prepared-input"
        } else {
            "request"
        };
        let base = read(&format!("{dir}/{input}.json"));
        let check = |name: &str, facts, expected: &Value| {
            let label = format!("{domain}/{scenario}/{name}");
            let record = run(&policy, facts, &Unbound);
            assert!(
                record.observations.is_empty(),
                "{label} unexpectedly called a provider"
            );
            expect(&label, &record, expected);
        };
        check(
            "baseline",
            base.clone(),
            &read(&format!("{dir}/expected.json")),
        );
        assert!(!rows.is_empty(), "{dir}");
        let mut names = BTreeSet::new();
        for case in rows {
            assert!(
                names.insert(case.name.clone()),
                "duplicate in {dir}: {}",
                case.name
            );
            let mut facts = base.clone();
            overlay(&mut facts, &case.changes);
            assert_ne!(facts, base, "{} changes nothing", case.name);
            check(&case.name, facts, &case.expected);
        }
        // Each example defines its own required field and routing behavior.
        let key = match scenario.as_str() {
            "payment" => "type",
            "resource-access" => "action",
            "tool-call" => "tool",
            _ => "operation",
        };
        let mut missing = base.clone();
        missing.as_object_mut().unwrap().remove(key);
        let mut wrong_type = base.clone();
        wrong_type[key] = json!(42);
        for invalid in [
            missing,
            wrong_type,
            json!({"event": base}),
            json!({"facts": base}),
        ] {
            let rec = run(&policy, invalid, &Unbound);
            assert_eq!(rec.result.unwrap_err().code, "E_INPUT_SCHEMA", "{dir}");
            assert!(rec.observations.is_empty());
        }

        let mut unknown = base;
        unknown[key] = json!("unregistered");
        let rec = run(&policy, unknown, &Unbound);
        assert!(rec.observations.is_empty());
        match scenario.as_str() {
            "payment" => expect(
                "payment catch-all",
                &rec,
                &decision("PASS", "NON_PAYMENT", &[]),
            ),
            "tool-call" => expect(
                "unknown tool",
                &rec,
                &decision("DECLINE", "TOOL_DENIED", &[]),
            ),
            _ => assert_eq!(rec.result.unwrap_err().code, "E_NO_PIPELINE_MATCH", "{dir}"),
        }
    }
}
#[test]
fn risk() {
    suite("risk")
}
#[test]
fn fraud() {
    suite("fraud")
}
#[test]
fn security() {
    suite("security")
}
#[test]
fn agent_governance() {
    suite("agent-governance")
}
