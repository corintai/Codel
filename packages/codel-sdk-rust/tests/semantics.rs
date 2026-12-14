use codel::{Policy, Result, Unbound, Value};
use serde_json::json;

fn compile(doc: &str, input: &str) -> Result<Policy> {
    Policy::compile(&["registry.yaml"], input, |_| Ok(doc.to_owned()))
}
const CONTRACT:&str="name: credit\nfields: {type: {type: string, required: true}, credit_score: {type: number, required: true}, blocked: {type: boolean, required: false}}";
fn worked() -> String {
    let text = include_str!("../../../spec/0.2/overall.md")
        .split_once("## Worked example\n")
        .unwrap()
        .1
        .split_once("## Ruleset modes\n")
        .unwrap()
        .0;
    text.split("\x60\x60\x60yaml\n")
        .skip(1)
        .map(|s| s.split_once("\x60\x60\x60").unwrap().0)
        .collect::<Vec<_>>()
        .join("---\n")
}
#[test]
fn normative_example_and_presence() {
    let p = compile(&worked(), CONTRACT).unwrap();
    let run = |score, blocked: Option<Value>| {
        let mut facts = json!({"type":"credit_application","credit_score":score});
        if let Some(v) = blocked {
            facts["blocked"] = v;
        }
        p.execute(facts, 0, &Unbound)
    };
    for (score, limit) in [
        (599, 200000),
        (600, 500000),
        (699, 500000),
        (700, 800000),
        (720, 800000),
    ] {
        let out = run(score, Some(json!(false))).unwrap();
        assert_eq!(out["outcome"], "approve");
        assert_eq!(out["set"]["credit_limit"], limit);
        assert_eq!(out["actions"], json!(["CREATE_OFFER"]));
    }
    assert_eq!(
        run(720, Some(json!(true))).unwrap()["reasons"][0]["code"],
        "BLOCKLIST_HIT"
    );
    let missing = run(720, None).unwrap();
    assert_eq!(missing["outcome"], "hold");
    assert!(missing.get("set").is_none());
    for v in [json!(null), json!("false")] {
        assert_eq!(run(720, Some(v)).unwrap_err().code, "E_INPUT_SCHEMA")
    }
}
#[test]
fn reject_cross_version_unguarded_and_invalid_scope() {
    for (from, to) in [
        ("codel: \"0.2\"", "version: \"0.2\""),
        ("codel: \"0.2\"", "codel: 0.2"),
        ("exists(facts.blocked)", "true"),
        ("facts.credit_score < 600", "total_score < 600"),
        ("facts.credit_score < 600", "event.credit_score < 600"),
        ("next: calculate", "next: screen"),
        ("results.limit_table.signal", "results.limit_table.score"),
    ] {
        let src = worked();
        assert!(src.contains(from));
        assert!(compile(&src.replace(from, to), CONTRACT).is_err(), "{to}");
    }
}
const DOC: &str = r#"codel: "0.2"
registry: [{pipeline: quote, when: "true"}]
pipeline:
  id: quote
  name: Quote
  entry: check
  steps:
    - step: {type: ruleset, name: Check, id: check, ruleset: pricing, next: end}
  decision:
    - when: results.pricing.signal == "pass"
      results:
        outcome: approve
        set:
          old: ${vars.old}
          new: ${vars.limit}
    - default: true
      results: {outcome: decline}
ruleset:
  id: pricing
  mode: all
  rules: [first, second]
  conclusion: [{when: total_score == 50, signal: pass}, {default: true, signal: decline}]
rule:
  - id: first
    name: Start
    when: "true"
    set: {vars.limit: 1}
    score: 20
  - id: second
    name: Finish
    when: "true"
    set:
      vars.limit: 2
      vars.old: ${vars.limit}
    score: 30
"#;
#[test]
fn simultaneous_assignments_local_score_overflow_and_veto() {
    let run = |doc: &str| {
        compile(doc, CONTRACT).unwrap().execute(
            json!({"type":"credit_application","credit_score":720}),
            0,
            &Unbound,
        )
    };
    assert_eq!(run(DOC).unwrap()["set"], json!({"old":1,"new":2}));
    assert_eq!(
        run(&DOC.replace("score: 20", "score: 2147483647"))
            .unwrap_err()
            .code,
        "E_SCORE_OVERFLOW"
    );
    let veto = DOC
        .lines()
        .filter(|l| !l.contains("conclusion:"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("mode: all", "mode: veto")
        .replace("score: 20", "score: 0")
        .replace("vars.limit: 2", "vars.limit: ${1 / 0}");
    assert!(compile(&veto, CONTRACT).is_err());
    let veto = veto
        .replace("vars.old: ${vars.limit}", "vars.old: 1")
        .replace("old: ${vars.old}", "old: 1");
    assert_eq!(run(&veto).unwrap()["outcome"], "decline");
}
#[test]
fn missing_imports_and_cycles_stop_before_execution() {
    for path in ["registry.yaml", "../another.yaml", "missing.yaml"] {
        let doc=format!("codel: \"0.2\"\nimport: {{pipelines: [{path}]}}\nregistry: [{{when: 'true', pipeline: p}}]");
        let res = Policy::from_sources(
            &["registry.yaml"],
            CONTRACT,
            &[("registry.yaml".into(), doc)].into(),
        );
        assert!(res.is_err());
    }
}

#[test]
fn identical_immutable_guards_reestablish_availability() {
    let doc = DOC
        .replace(
            "ruleset: pricing, next: end",
            "ruleset: pricing, when: facts.credit_score > 500, next: end",
        )
        .replace(
            "when: results.pricing.signal",
            "when: facts.credit_score > 500 && results.pricing.signal",
        );
    let p = compile(&doc, CONTRACT).unwrap();
    for (score, outcome) in [(500, "decline"), (501, "approve")] {
        let result = p
            .execute(
                json!({"type":"credit_application","credit_score":score}),
                0,
                &Unbound,
            )
            .unwrap();
        assert_eq!(result["outcome"], outcome);
    }
    assert_eq!(
        compile(&doc.replace("500 &&", "400 &&"), CONTRACT)
            .unwrap_err()
            .code,
        "E_INVALID_REF"
    );
}
#[test]
fn a_missing_field_is_not_an_explicit_null() {
    assert_eq!(
        codel::compare(
            &json!({"outcome":"pass","set":{"a":null}}),
            &json!({"outcome":"pass","set":{"b":null}}),
            &Value::Null
        ),
        vec!["set"]
    );
}

#[test]
fn router_bypass_requires_the_correct_immutable_guard() {
    let doc = DOC
        .replace("entry: check", "entry: select_path")
        .replace(
            "  steps:",
            r#"  steps:
    - step:
        id: select_path
        name: Select
        type: router
        routes: [{when: facts.blocked, next: end}]
        default: check"#,
        )
        .replace(
            "when: results.pricing",
            "when: '!facts.blocked && results.pricing",
        )
        .replace("== \"pass\"", "== \"pass\"'");
    let contract = CONTRACT.replace("required: false", "required: true");
    let p = compile(&doc, &contract).unwrap();
    for (blocked, outcome) in [(true, "decline"), (false, "approve")] {
        assert_eq!(
            p.execute(
                json!({"type":"quote","credit_score":710,"blocked":blocked}),
                0,
                &Unbound
            )
            .unwrap()["outcome"],
            outcome
        );
    }
    assert!(compile(&doc.replace("!facts", "facts"), &contract).is_err());
}

#[test]
fn budget_errors_replay_without_a_trace() {
    let policy = compile(DOC, CONTRACT).unwrap();
    let limits = codel::ExecutionLimits {
        max_evaluations: 1,
        ..Default::default()
    };
    let record = policy.record_with(
        json!({"type":"credit_application","credit_score":720}),
        0,
        &Unbound,
        limits,
        false,
    );
    assert_eq!(
        record.result.as_ref().unwrap_err().code,
        "E_EXECUTION_LIMIT"
    );
    assert!(record.trace.is_empty());
    assert_eq!(policy.replay(&record).unwrap(), record);
}

#[test]
fn service_defaults_and_integer_timeouts() {
    let doc = DOC.to_owned()
        + r#"service:
  name: catalog
  timeout_ms: 1500.0
  operations:
    lookup:
      method: GET
      path: /items/{id}
      params: {id: "${facts.type}"}
"#;
    let validated = codel::validate(&doc).unwrap();
    assert_eq!(validated[0]["service"]["timeout_ms"].as_u64(), Some(1500));
    compile(&doc, CONTRACT).unwrap();
    assert!(compile(&doc.replace("facts.type", "facts.unknown"), CONTRACT).is_err());
    assert!(compile(&doc.replace("/items/{id}", "/items/{}"), CONTRACT).is_err());
}
