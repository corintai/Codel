use codel::{Policy, Result, Unbound, Value};
use serde_json::json;

fn compile(doc: &str, input: &str) -> Result<Policy> {
    Policy::compile(&["registry.yaml"], input, |_| Ok(doc.to_owned()))
}
const CONTRACT:&str="name: credit\nfields: {type: {type: STRING, required: true}, credit_score: {type: NUMBER, required: true}, blocked: {type: BOOLEAN, required: false}}";
fn worked() -> String {
    let text = include_str!("../../../spec/0.1/overall.md")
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
        assert_eq!(out["outcome"], "APPROVE");
        assert_eq!(out["set"]["credit_limit"], limit);
        assert_eq!(out["actions"], json!([{"action":"CREATE_OFFER"}]));
    }
    assert_eq!(
        run(720, Some(json!(true))).unwrap()["reasons"][0]["code"],
        "BLOCKLIST_HIT"
    );
    let missing = run(720, None).unwrap();
    assert_eq!(missing["outcome"], "HOLD");
    assert!(missing.get("set").is_none());
    for v in [json!(null), json!("false")] {
        assert_eq!(run(720, Some(v)).unwrap_err().code, "E_INPUT_SCHEMA")
    }
}
#[test]
fn enums_are_case_sensitive_in_yaml_and_expressions() {
    for (from, to) in [("mode: ALL", "mode: all"), ("signal: PASS", "signal: pass")] {
        assert!(DOC.contains(from));
        assert!(
            compile(&DOC.replacen(from, to, 1), CONTRACT).is_err(),
            "{to}"
        );
    }
    let source = worked();
    for (from, to) in [
        ("mode: VETO", "mode: Veto"),
        ("outcome: APPROVE", "outcome: approve"),
        ("visibility: INTERNAL", "visibility: internal"),
        (r#"status == "COMPLETED""#, r#"status == "completed""#),
        (r#"signal == "PASS""#, r#"signal == "pass""#),
        (r#"signal == "PASS""#, "signal == PASS"),
    ] {
        assert!(source.contains(from));
        assert!(
            compile(&source.replacen(from, to, 1), CONTRACT).is_err(),
            "{to}"
        );
    }
    assert!(compile(&source, &CONTRACT.replace("type: STRING", "type: string")).is_err());
    let quoted = source.replace("outcome: APPROVE", r#"outcome: "APPROVE""#);
    compile(&quoted, CONTRACT).unwrap();
}

#[test]
fn reject_cross_version_unguarded_and_invalid_scope() {
    for (from, to) in [
        ("codel: \"0.1\"", "version: \"0.1\""),
        ("codel: \"0.1\"", "codel: 0.1"),
        ("exists(facts.blocked)", "true"),
        ("when: facts.blocked", "when: total_score < 600"),
        ("when: facts.blocked", "when: event.credit_score < 600"),
        (
            "columns: [facts.credit_score]",
            "columns: [event.credit_score]",
        ),
        ("next: calculate", "next: screen"),
        ("results.calculate.signal", "results.calculate.score"),
    ] {
        let src = worked();
        assert!(src.contains(from));
        assert!(compile(&src.replace(from, to), CONTRACT).is_err(), "{to}");
    }
}
const DOC: &str = r#"codel: "0.1"
registry: [{pipeline: quote, when: "true"}]
pipeline:
  id: quote
  name: Quote
  step:
    - {id: check, ruleset: pricing, next: end}
  decision:
    - when: results.check.signal == "PASS"
      results:
        outcome: APPROVE
        set:
          old: ${vars.old}
          new: ${vars.limit}
    - default: true
      results: {outcome: DECLINE}
ruleset:
  id: pricing
  mode: ALL
  rules: [first, second]
  conclusion: [{when: total_score == 50, signal: PASS}, {default: true, signal: DECLINE}]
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
fn step_selector_is_unique_and_end_is_reserved() {
    let row = "{id: check, ruleset: pricing, next: end}";
    compile(DOC, CONTRACT).unwrap();
    for invalid in [
        "{id: check, next: end}",
        "{id: check, rule: first, ruleset: pricing, next: end}",
        "{id: check, type: RULESET, ruleset: pricing, next: end}",
        "{step: {id: check, ruleset: pricing, next: end}}",
        "{id: check, name: '', ruleset: pricing, next: end}",
        "{id: end, ruleset: pricing, next: end}",
    ] {
        let err = compile(&DOC.replace(row, invalid), CONTRACT).unwrap_err();
        assert_eq!(err.code, "E_INVALID_STRUCTURE", "{invalid}");
    }
    let unknown = DOC.replace("next: end", "next: END");
    assert_eq!(
        compile(&unknown, CONTRACT).unwrap_err().code,
        "E_INVALID_GRAPH"
    );
}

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
        .replace("mode: ALL", "mode: VETO")
        .replace("score: 20", "score: 0")
        .replace("vars.limit: 2", "vars.limit: ${1 / 0}");
    assert!(compile(&veto, CONTRACT).is_err());
    let veto = veto
        .replace("vars.old: ${vars.limit}", "vars.old: 1")
        .replace("old: ${vars.old}", "old: 1");
    assert_eq!(run(&veto).unwrap()["outcome"], "DECLINE");
}
#[test]
fn missing_imports_and_cycles_stop_before_execution() {
    for path in ["registry.yaml", "../another.yaml", "missing.yaml"] {
        let doc=format!("codel: \"0.1\"\nimport: {{pipelines: [{path}]}}\nregistry: [{{when: 'true', pipeline: p}}]");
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
            "when: results.check.signal",
            "when:\n        all:\n          - facts.credit_score > 500\n          - results.check.signal",
        );
    let p = compile(&doc, CONTRACT).unwrap();
    for (score, outcome) in [(500, "DECLINE"), (501, "APPROVE")] {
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
        compile(
            &doc.replace("- facts.credit_score > 500", "- facts.credit_score > 400"),
            CONTRACT
        )
        .unwrap_err()
        .code,
        "E_INVALID_REF"
    );
}
#[test]
fn a_missing_field_is_not_an_explicit_null() {
    assert_eq!(
        codel::compare(
            &json!({"outcome":"PASS","set":{"a":null}}),
            &json!({"outcome":"PASS","set":{"b":null}}),
            &Value::Null
        ),
        vec!["set"]
    );
}

#[test]
fn router_bypass_requires_the_correct_immutable_guard() {
    let doc = DOC
        .replace(
            "  step:",
            r#"  step:
    - id: select_path
      name: Select
      route: [{when: facts.blocked, next: end}, {default: true, next: check}]"#,
        )
        .replace(
            "when: results.check",
            "when:\n        all:\n          - not: [facts.blocked]\n          - results.check",
        );
    let contract = CONTRACT.replace("required: false", "required: true");
    let p = compile(&doc, &contract).unwrap();
    for (blocked, outcome) in [(true, "DECLINE"), (false, "APPROVE")] {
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
    assert!(compile(
        &doc.replace("not: [facts.blocked]", "facts.blocked"),
        &contract
    )
    .is_err());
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
  - id: catalog
    from: catalog
    timeout_ms: 1500.0
    operation:
      - id: lookup
        read_only: true
        params: {id: "${facts.type}"}
"#;
    assert!(codel::validate(&doc).is_err());
    let doc = doc.replace("    timeout_ms: 1500.0\n", "");
    compile(&doc, CONTRACT).unwrap();
    assert!(compile(&doc.replace("facts.type", "facts.unknown"), CONTRACT).is_err());
    assert!(compile(
        &doc.replace("read_only: true", "path: /items/{id}"),
        CONTRACT
    )
    .is_err());
}

#[test]
fn graph_entry_is_unique_and_independent_of_source_order() {
    let row = "{id: check, ruleset: pricing, next: end}";
    let earlier = "{id: earlier, ruleset: pricing, when: facts.credit_score < 500, next: check}";
    let doc = DOC
        .replace(row, &format!("{row}\n    - {earlier}"))
        .replace(
            "when: results.check.signal",
            r#"when:
        all:
          - results.earlier.status == "SKIPPED"
          - results.check.signal"#,
        );
    let p = compile(&doc, CONTRACT).unwrap();
    for (score, expected) in [(450, "DECLINE"), (700, "APPROVE")] {
        let result = p
            .execute(
                json!({"type":"credit_application","credit_score":score}),
                0,
                &Unbound,
            )
            .unwrap();
        assert_eq!(result["outcome"], expected);
    }
    for invalid in [
        doc.replace("next: check", "next: end"),
        doc.replace("next: end", "next: earlier"),
        doc.replace("next: check", "next: earlier"),
    ] {
        assert_eq!(
            compile(&invalid, CONTRACT).unwrap_err().code,
            "E_INVALID_GRAPH"
        );
    }
    assert_eq!(
        compile(&DOC.replace("  step:", "  entry: check\n  step:"), CONTRACT)
            .unwrap_err()
            .code,
        "E_UNKNOWN_FIELD"
    );
    assert_eq!(
        compile(&DOC.replace("results.check.", "results.pricing."), CONTRACT)
            .unwrap_err()
            .code,
        "E_INVALID_REF"
    );
}

#[test]
fn router_uses_one_final_default_even_when_guard_skips_routes() {
    let doc = DOC
        .replace(
            "  step:",
            r#"  step:
    - id: branch
      when: facts.credit_score > 500
      route:
        - when: "true"
          next: check
        - default: true
          next: fallback
    - id: fallback
      rule: first
      next: end"#,
        )
        .replace(
            r#"when: results.check.signal == "PASS""#,
            "when: {all: [exists(vars.old), exists(vars.limit)]}",
        );
    let p = compile(&doc, CONTRACT).unwrap();
    for (score, expected) in [(400, "DECLINE"), (600, "APPROVE")] {
        let out = p
            .execute(
                json!({"type":"credit_application","credit_score":score}),
                0,
                &Unbound,
            )
            .unwrap();
        assert_eq!(out["outcome"], expected);
    }
    for replacement in [
        "      default: fallback",
        "        - when: 'true'\n          next: fallback",
        "        - default: true\n          when: 'true'\n          next: fallback",
        "        - {default: true, next: fallback}\n        - {default: true, next: check}",
        "        - {default: true, next: fallback}\n        - {when: 'true', next: check}",
    ] {
        let invalid = doc.replace(
            "        - default: true\n          next: fallback",
            replacement,
        );
        assert_eq!(
            compile(&invalid, CONTRACT).unwrap_err().code,
            "E_INVALID_STRUCTURE"
        );
    }
}

#[test]
fn immutable_condition_groups_restore_call_results() {
    let guard = "{any: [{all: [facts.credit_score > 500, facts.credit_score < 700]}, {not: [facts.credit_score < 800]}]}";
    let doc = DOC
        .replace("pricing, next:", &format!("pricing, when: {guard}, next:"))
        .replace(
            r#"when: results.check.signal == "PASS""#,
            &format!(r#"when: {{all: [{guard}, 'results.check.signal == "PASS"']}}"#),
        );
    let p = compile(&doc, CONTRACT).unwrap();
    for (score, expected) in [
        (450, "DECLINE"),
        (620, "APPROVE"),
        (750, "DECLINE"),
        (820, "APPROVE"),
    ] {
        let out = p
            .execute(
                json!({"type":"credit_application","credit_score":score}),
                0,
                &Unbound,
            )
            .unwrap();
        assert_eq!(out["outcome"], expected);
    }
    assert_eq!(
        compile(&doc.replacen("500", "550", 1), CONTRACT)
            .unwrap_err()
            .code,
        "E_INVALID_REF"
    );
}

#[test]
fn result_patterns_are_strings_but_membership_checks_whole_signals() {
    let comparison = r#"results.check.signal == "PASS""#;
    for condition in [
        r#"results.check.signal regex "^PA""#,
        r#"results.check.signal contains "AS""#,
        r#"results.check.status starts_with "COMP""#,
        r#"results.check.status ends_with "TED""#,
        r#"results.check.signal in ["PASS", "DECLINE"]"#,
    ] {
        let p = compile(&DOC.replace(comparison, condition), CONTRACT).unwrap();
        assert_eq!(
            p.execute(
                json!({"type":"credit_application","credit_score":700}),
                0,
                &Unbound
            )
            .unwrap()["outcome"],
            "APPROVE"
        );
    }
    for condition in [
        r#"results.check.signal in ["PASS", "REVIEW"]"#,
        r#"'"WRONG" != results.check.status'"#,
    ] {
        assert_eq!(
            compile(&DOC.replace(comparison, condition), CONTRACT)
                .unwrap_err()
                .code,
            "E_INVALID_REF"
        );
    }
}

#[test]
fn conditional_service_replacement_only_guarantees_shared_fields() {
    let doc = r#"codel: "0.1"
registry: [{pipeline: verify, when: "true"}]
service:
  - id: lookup
    from: lookup
    operation:
      - id: initial
        read_only: true
        response: {fields: {original: INTEGER, common: INTEGER}}
      - id: refresh
        read_only: true
        response: {fields: {updated: INTEGER, common: INTEGER}}
pipeline:
  id: verify
  name: Verify
  step:
    - {id: first, service: lookup.initial, output: service.data, next: second}
    - id: second
      service: lookup.refresh
      when: facts.credit_score > 500
      output: service.data
      next: end
  decision:
    - when: service.data.common > 0
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
"#;
    compile(doc, CONTRACT).unwrap();
    for field in ["original", "updated", "missing"] {
        let invalid = doc.replace("data.common", &format!("data.{field}"));
        assert_eq!(
            compile(&invalid, CONTRACT).unwrap_err().code,
            "E_INVALID_REF"
        );
    }
    let guarded = doc.replace(
        "service.data.common > 0",
        "{all: [facts.credit_score > 500, service.data.updated > 0]}",
    );
    compile(&guarded, CONTRACT).unwrap();
    let branches = doc
        .replace(
            "output: service.data, next: second}",
            "output: service.data, next: end}",
        )
        .replace("      when: facts.credit_score > 500\n", "")
        .replace(
            "  step:",
            r#"  step:
    - id: choose
      route:
        - {when: facts.credit_score > 500, next: second}
        - {default: true, next: first}"#,
        );
    compile(&branches, CONTRACT).unwrap();
    for field in ["original", "updated"] {
        assert_eq!(
            compile(
                &branches.replace("data.common", &format!("data.{field}")),
                CONTRACT
            )
            .unwrap_err()
            .code,
            "E_INVALID_REF"
        );
    }
}
