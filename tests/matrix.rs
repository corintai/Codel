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
    let mut cases = cases;
    // Provider-backed examples keep boundary inputs and synthetic replies together.
    // Keep checking the same malformed input and routing cases for every policy.
    let examples: BTreeSet<_> = std::fs::read_dir(root(&format!("../examples/test/{domain}")))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("request.json").is_file())
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
        .collect();
    for scenario in &examples {
        if root(&format!(
            "../examples/test/{domain}/{scenario}/fixtures.json"
        ))
        .is_file()
        {
            assert!(
                cases.insert(scenario.clone(), Vec::new()).is_none(),
                "duplicate suite {scenario}"
            );
        }
    }
    assert_eq!(cases.keys().cloned().collect::<BTreeSet<_>>(), examples);
    for (scenario, rows) in cases {
        let dir = format!("../examples/test/{domain}/{scenario}");
        let policy = policy(&format!("../examples/policies/{domain}"));
        let base = read(&format!("{dir}/request.json"));
        let check = |name: &str, facts, expected: &Value| {
            let label = format!("{domain}/{scenario}/{name}");
            let record = run(&policy, facts, &Unbound);
            assert!(
                record.observations.is_empty(),
                "{label} unexpectedly called a provider"
            );
            expect(&label, &record, expected);
        };
        let expected = read(&format!("{dir}/expected.json"));
        let fixture = root(&format!("{dir}/fixtures.json"));
        if fixture.is_file() {
            let suite = codel::Fixtures::parse(&std::fs::read(fixture).unwrap()).unwrap();
            let records = suite.verify(&policy, &base, &expected, None).unwrap();
            assert!(records.len() > 1, "{dir} needs boundary cases");
        } else {
            check("baseline", base.clone(), &expected);
            assert!(!rows.is_empty(), "{dir}");
        }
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
        let key = "operation";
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

        // No unrelated operation may enter the payment fallback or tool authorization.
        if matches!(scenario.as_str(), "payment" | "tool-call") {
            let mut unmatched = base.clone();
            unmatched[key] = json!("unregistered");
            let rec = run(&policy, unmatched, &Unbound);
            assert_eq!(rec.result.unwrap_err().code, "E_NO_PIPELINE_MATCH", "{dir}");
            assert!(rec.observations.is_empty());
        }
        let mut unknown = base;
        unknown[match scenario.as_str() {
            "payment" => "type",
            "tool-call" => "tool",
            _ => key,
        }] = json!("unregistered");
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

#[test]
fn invalid_identifiers_and_counts_stop_before_providers() {
    for (domain, scenario, path, value) in [
        ("agent-governance", "", "/subject", json!("　 ")),
        ("agent-governance", "agent-tool", "/tool", json!(" ")),
        (
            "agent-governance",
            "knowledge-ingestion",
            "/author_id",
            json!(" "),
        ),
        (
            "agent-governance",
            "knowledge-ingestion",
            "/link_count",
            json!(-1),
        ),
        (
            "agent-governance",
            "purchase-budget",
            "/budget_id",
            json!(" "),
        ),
        ("agent-governance", "inference", "/subject", json!(" ")),
        ("risk", "renewal", "/subject", json!(" ")),
        ("risk", "credit-scoring", "/late_payments_12m", json!(-1)),
        ("risk", "credit-scoring", "/history_months", json!(-1)),
        ("risk", "credit-scoring", "/utilization_bps", json!(-1)),
        ("risk", "overdue-management", "/days_past_due", json!(-1)),
        ("risk", "exposure-control", "/account_id", json!(" ")),
        ("security", "download", "/subject", json!(" ")),
        ("fraud", "payment/online", "/request_id", json!(" ")),
        ("fraud", "payment/online", "/amount_cents", json!(0)),
        ("fraud", "payment", "/customer/id", json!(" ")),
        ("fraud", "payment", "/customer/email", json!(" ")),
        ("fraud", "payment", "/currency", json!(" ")),
        ("fraud", "account-takeover", "/device_id", json!(" ")),
        ("fraud", "fraud-ring", "/instrument", json!(" ")),
    ] {
        let mut facts = read(&format!(
            "../examples/test/{domain}/{scenario}/request.json"
        ));
        *facts.pointer_mut(path).unwrap() = value;
        let p = policy(&format!("../examples/policies/{domain}"));
        let rec = run(&p, facts, &Unbound);
        assert_eq!(
            rec.result.unwrap_err().code,
            "E_NO_PIPELINE_MATCH",
            "{domain}/{scenario}{path}"
        );
        assert!(rec.observations.is_empty(), "{domain}/{scenario}{path}");
    }
}
