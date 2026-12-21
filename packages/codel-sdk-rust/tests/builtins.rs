use codel::{Call, Policy, Result, Unbound, Value};
use serde_json::json;

const INPUT: &str = r#"name: test
fields:
  label: {type: STRING, required: false}
  roles: {type: ARRAY, items: STRING, required: true}
  amount: {type: INTEGER, required: true}
"#;
const BASE: &str = r#"codel: "0.1"
registry: [{pipeline: check, when: "true"}]
pipeline:
  id: check
  decision:
    - default: true
      results:
        outcome: PASS
        set:
          value: '${EXPR}'
"#;
fn policy(doc: &str) -> Result<Policy> {
    Policy::compile(&["registry.yaml"], INPUT, |_| Ok(doc.to_owned()))
}
fn facts() -> Value {
    json!({"amount": 5, "roles": ["read", "read", "write"]})
}
fn run(expr: &str) -> Result<Value> {
    let p = policy(&BASE.replace("EXPR", expr))?;
    let tape = p.record(facts(), 0, &Unbound);
    assert_eq!(p.replay(&tape)?, tape);
    Ok(tape.result?["set"]["value"].clone())
}

#[test]
fn scalar_results_and_replay() {
    for (expr, expected) in [
        ("exists(facts.label)", json!(false)),
        ("min(5, -2)", json!(-2)),
        ("max(facts.amount, 2.0)", json!(5.0)),
        ("min(1, 1.0)", json!(1.0)),
        ("min(1.0, 1)", json!(1.0)),
        ("abs(-9007199254740991)", json!(9007199254740991i64)),
        ("abs(-1.5)", json!(1.5)),
        ("sqrt(9)", json!(3.0)),
        ("round(facts.amount / 2)", json!(3)),
        ("round(-2.5)", json!(-3)),
        ("round(-0.2)", json!(0)),
        ("trunc(-1.9)", json!(-1)),
        ("floor(-1.1)", json!(-2)),
        ("ceil(-1.1)", json!(-1)),
        (r#"length("汉🦀e\u0301")"#, json!(4)),
        (r#"trim("　 a b\t")"#, json!("a b")),
        (r#"upper("straße")"#, json!("STRASSE")),
        (r#"lower(trim(" ÉTÉ "))"#, json!("été")),
        ("size(facts.roles)", json!(3)),
        ("size([])", json!(0)),
        ("intersects([1, -0.0], [0])", json!(true)),
        ("intersects([1], [1.0])", json!(true)),
        ("intersects([], [])", json!(false)),
        ("subset([], [])", json!(true)),
        ("subset([true], [])", json!(false)),
        (r#"subset(facts.roles, ["read", "write"])"#, json!(true)),
        (r#"subset(["read", "delete"], facts.roles)"#, json!(false)),
    ] {
        assert_eq!(
            run(expr).unwrap_or_else(|e| panic!("{expr}: {e}")),
            expected,
            "{expr}"
        );
    }
}

#[test]
fn static_failures_include_skipped_calls() {
    for (expr, code) in [
        ("size(facts.amount)", "E_TYPE"),
        ("length(facts.roles)", "E_TYPE"),
        ("abs(true)", "E_TYPE"),
        ("min(null, true)", "E_TYPE"),
        ("length(null)", "E_TYPE"),
        ("min(1)", "E_TYPE"),
        ("exists()", "E_TYPE"),
        ("max(1, 2, 3)", "E_TYPE"),
        ("size([1, true])", "E_TYPE"),
        ("subset([1], facts.roles)", "E_TYPE"),
        ("intersects([true], [1])", "E_TYPE"),
        ("false && trim(2) == trim(3)", "E_TYPE"),
        ("length(facts.label)", "E_INVALID_REF"),
        ("exists(trim(facts.label))", "E_INVALID_REF"),
        ("now()", "E_INVALID_REF"),
        ("LOWER(1)", "E_INVALID_REF"),
        ("starts_with(1, 2)", "E_INVALID_REF"),
    ] {
        assert_eq!(
            policy(&BASE.replace("EXPR", expr)).unwrap_err().code,
            code,
            "{expr}"
        );
    }
    let list = BASE.replace("EXPR", "size(list.users)");
    assert_eq!(policy(&list).unwrap_err().code, "E_INVALID_REF");
}

#[test]
fn numeric_limits_and_nulls_are_context_specific() {
    for expr in ["sqrt(-0.0)", "min(-0.0, 0.0)", "max(0.0, -0.0)"] {
        assert_eq!(run(expr).unwrap().to_string(), "0.0");
    }
    for expr in ["sqrt(-1)", "floor(9007199254740992.0)", "trunc(-1e40)"] {
        assert_eq!(run(expr).unwrap_err().code, "E_NUMBER_OVERFLOW", "{expr}");
    }
    assert_eq!(run("max(1 / 0, 2)").unwrap_err().code, "E_DIVISION_BY_ZERO");
    let feature = |formula: &str, expression: &str| {
        let doc = format!(
            "{}feature:\n  - id: score\n    expression: '{formula}'\n",
            BASE.replace("EXPR", expression)
        );
        policy(&doc)?.execute(facts(), 0, &Unbound)
    };
    assert_eq!(
        feature("trunc(5 / 2)", "feature.score").unwrap()["set"]["value"],
        2
    );
    assert_eq!(
        feature("max(1 / 0, 2)", "feature.score == null").unwrap()["set"]["value"],
        true
    );
    for expr in [
        "-null",
        "null * 5",
        "facts.amount / null",
        "floor(-null + 3)",
        "abs(null)",
        "sqrt(null)",
        "min(1, null)",
        "max(null, 1)",
        "round(null)",
        "trunc(null)",
        "ceil(null)",
        "null % 3",
    ] {
        assert_eq!(run(&format!("({expr}) == null")).unwrap(), true, "{expr}");
        assert_eq!(
            feature(expr, "feature.score == null").unwrap()["set"]["value"],
            true,
            "{expr}"
        );
    }
    assert_eq!(
        feature("1 / 0", "max(feature.score, 2) == null").unwrap()["set"]["value"],
        true
    );
    // A null expression cannot populate a required scalar output.
    assert_eq!(run("null * 5").unwrap_err().code, "E_TYPE");
    assert_eq!(
        run("null * (1 / 0)").unwrap_err().code,
        "E_DIVISION_BY_ZERO"
    );
    assert_eq!(
        run("max(null, sqrt(-1))").unwrap_err().code,
        "E_NUMBER_OVERFLOW"
    );
    for expr in [
        "length(facts.label)",
        "size(facts.roles)",
        "exists(facts.amount)",
    ] {
        assert_eq!(
            feature(expr, "feature.score").unwrap_err().code,
            "E_INVALID_REF"
        );
    }
}

#[test]
fn calls_guard_conditional_service_outputs_and_validate_dynamic_arrays() {
    let source = r#"codel: "0.1"
registry: [{pipeline: check, when: "true"}]
pipeline:
  id: check
  step:
    - id: load
      service: access.roles
      when:
        all:
          - exists(facts.label)
          - length(trim(facts.label)) > 0
      next: end
  decision:
    - when:
        all:
          - exists(facts.label)
          - length(trim(facts.label)) > 0
          - results.load.status == "COMPLETED"
      results:
        outcome: APPROVE
        set:
          allowed: '${intersects(facts.roles, service.load.grants)}'
    - default: true
      results: {outcome: REVIEW}
"#;
    let p = policy(source).unwrap();
    assert_eq!(
        p.execute(facts(), 1, &Unbound).unwrap()["outcome"],
        "REVIEW"
    );
    let mut input = facts();
    input["label"] = json!("alice");
    for grants in [
        json!(["read"]),
        json!(["read", null]),
        json!(["read", 1]),
        json!([{}]),
        json!(null),
    ] {
        let provider = |_: &Call| Ok(json!({"status":200,"body":{"grants":grants}}));
        let tape = p.record(input.clone(), 1, &provider);
        assert_eq!(tape.observations.len(), 1);
        assert_eq!(p.replay(&tape).unwrap(), tape);
        if grants == json!(["read"]) {
            assert_eq!(tape.result.unwrap()["set"]["allowed"], true);
        } else {
            assert_eq!(tape.result.unwrap_err().code, "E_TYPE");
        }
    }
}
