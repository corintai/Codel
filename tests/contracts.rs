use crate::support::*;
use codel::{Policy, Unbound};
use serde_json::json;

const SOURCE: &str = include_str!("policies/case-review/registry.yaml");
const INPUT: &str = include_str!("policies/case-review/input-schema.yaml");
fn compile(source: &str) -> codel::Result<Policy> {
    Policy::compile(&["registry.yaml"], INPUT, |_| Ok(source.into()))
}
#[test]
fn flat_steps_expose_service_and_state_requirements() {
    let p = compile(SOURCE).unwrap();
    let states = p.requirements();
    for id in ["attempts", "last_severity"] {
        assert_eq!(states.get(&("state".into(), id.into())), Some(&true));
    }
    let service = Policy::load(
        &root("../examples/policies/fraud"),
        "registry.yaml",
        "input-schema.yaml",
    )
    .unwrap();
    assert_eq!(
        service
            .requirements()
            .get(&("service".into(), "customer_risk".into())),
        Some(&false)
    );
}

#[test]
fn invalid_edits_fail_before_execution() {
    for (from, to, code) in [
        ("codel: \"0.1\"", "codel: \"0.2\"", "E_INVALID_VERSION"),
        ("codel: \"0.1\"", "codel: 0.1", "E_INVALID_VERSION"),
        (
            "id: count",
            "id: count\n      id: repeated",
            "E_INVALID_STRUCTURE",
        ),
        ("next: classify", "next: count", "E_INVALID_GRAPH"),
        ("next: classify", "next: missing", "E_INVALID_GRAPH"),
        ("value: 1", "value: 0.5", "E_INVALID_STRUCTURE"),
        (
            "operation: INCREMENT",
            "operation: increment",
            "E_INVALID_STRUCTURE",
        ),
        (
            "value_type: INTEGER",
            "value_type: integer",
            "E_INVALID_STRUCTURE",
        ),
        ("facts.assigned", "facts.unknown", "E_INVALID_REF"),
        ("facts.operation", "event.operation", "E_INVALID_REF"),
        (
            "state: attempts",
            "state: undeclared",
            "E_UNRESOLVED_REFERENCE",
        ),
        (
            "value: ${facts.severity}",
            "value: ${facts.age_hours}",
            "E_TYPE",
        ),
        (
            "value: ${facts.severity}",
            "value: ${facts.severity + }",
            "E_INVALID_EXPRESSION",
        ),
    ] {
        let changed = SOURCE.replacen(from, to, 1);
        assert_ne!(changed, SOURCE);
        let e = compile(&changed).unwrap_err();
        assert_eq!(e.code, code, "edit {to}: {e}");
    }
}

#[test]
fn replay_rejects_a_changed_policy_or_a_changed_decision() {
    let dir = "../examples/policies/risk";
    let p = policy(dir);
    let facts = read("../examples/test/risk/risk-pricing/request.json");
    let mut rec = run(&p, facts, &Unbound);
    let changed = Policy::compile(
        &["registry.yaml"],
        &codel::read_source(&root(dir), "input-schema.yaml").unwrap(),
        |path| {
            Ok(codel::read_source(&root(dir), path)?
                .replace("vars.rate_bps: 550", "vars.rate_bps: 551"))
        },
    )
    .unwrap();
    assert_ne!(changed.revision(), p.revision());
    assert_eq!(changed.replay(&rec).unwrap_err().code, "E_REPLAY");
    rec.result.as_mut().unwrap()["outcome"] = json!("DECLINE");
    assert_eq!(p.replay(&rec).unwrap_err().code, "E_REPLAY");
}

#[test]
fn policy_roots_reject_import_cycles_and_escaping_paths() {
    for (path, code) in [
        ("registry.yaml", "E_INVALID_IMPORT"),
        ("../outside.yaml", "E_INVALID_IMPORT"),
        ("/outside.yaml", "E_INVALID_IMPORT"),
        ("missing.yaml", "E_INVALID_IMPORT"),
    ] {
        let entry=format!("codel: \"0.1\"\nimport: {{pipelines: [{path}]}}\nregistry: [{{when: 'true', pipeline: p}}]");
        let e = Policy::from_sources(
            &["registry.yaml"],
            INPUT,
            &[("registry.yaml".into(), entry)].into(),
        )
        .unwrap_err();
        assert_eq!(e.code, code, "{path}: {e}");
    }
}
