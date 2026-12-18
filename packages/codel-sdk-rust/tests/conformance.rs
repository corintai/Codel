//! Cross-stage regressions for the Codel 0.1 acceptance cases.
use codel::{err, validate, Call, Policy, Result, Unbound, Value};
use serde_json::json;

const INPUT: &str = "name: demo\nfields: {n: {type: INTEGER, required: true}}";
const BASE: &str = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: "Example"
  step:
    - {id: check, rule: large, next: end}
  decision:
    - when: results.check.matched
      results: {outcome: REVIEW, set: {limit: "${vars.limit}"}}
    - default: true
      results: {outcome: PASS}
rule:
  id: large
  name: "Large request"
  when: facts.n > 0
  set: {vars.limit: 500}
"#;

fn compile(doc: &str) -> Result<Policy> {
    Policy::compile(&["registry.yaml"], INPUT, |_| Ok(doc.to_owned()))
}

fn metric(decl: &str) -> Result<Policy> {
    compile(&format!(
        r#"codel: "0.1"
registry: [{{when: "true", pipeline: p}}]
pipeline:
  id: p
  name: "Measure"
  decision:
    - default: true
      results: {{outcome: PASS, set: {{value: "${{feature.x}}"}}}}
feature:
  - id: x
    from: orders
{decl}
"#
    ))
}

fn measure(policy: &Policy, response: Result<Value>) -> Result<Value> {
    let rec = policy.record(json!({"n":1}), 1767225600, &|_: &Call| response.clone());
    assert_eq!(policy.replay(&rec).unwrap(), rec);
    assert_eq!(rec.observations.len(), 1);
    Ok(rec.result?["set"]["value"].clone())
}

const TEMPORAL: &str = "    temporal: {method: TIME_SINCE, where: id == 1, unit: MINUTES}";
const LOOKUP: &str = "    lookup: {where: id == 'sample'}";
const AGG: &str = "    aggregate:\n      where: id == 1";

#[test]
fn feature_where_requires_bound_keys_and_defaults_the_value_field() {
    for invalid in [
        "lookup: {key: x}",
        "lookup: {by: {id: 1}}",
        "lookup: {where: id == 1, key: x}",
        "lookup: {where: {all: []}}",
        "lookup: {where: {all: [id == 1, id == 1]}}",
        "lookup: {where: id != 1}",
        "lookup: {where: id == null}",
        "lookup: {where: id == facts.n + 1}",
        "lookup: {where: id == facts.unknown}",
        "aggregate: {method: COUNT, by: {id: 1}}",
        "aggregate: {method: SUM, where: x > 0}",
        "temporal: {method: TIME_SINCE, unit: DAYS, by: {id: 1}}",
        "temporal: {method: TIME_SINCE, unit: DAYS, where: id != 1}",
        "type: AGGREGATION\n    method: COUNT\n    dimension: id\n    dimension_value: 1",
    ] {
        assert!(metric(&format!("    {invalid}")).is_err(), "{invalid}");
    }
    let sum = metric("    aggregate: {method: SUM, where: id == facts.n}").unwrap();
    let rows = json!([{"id":1,"x":4},{"id":2,"x":100},{"id":1,"x":7}]);
    assert_eq!(measure(&sum, Ok(rows)).unwrap(), 11);
}

#[test]
fn fallback_distinguishes_query_failure_from_missing_history() {
    for source in [TEMPORAL, LOOKUP] {
        let plain = metric(source).unwrap();
        let recover = metric(&format!("{source}\n    fallback: 7")).unwrap();
        for code in ["E_PROVIDER", "E_TRANSPORT", "E_TIMEOUT"] {
            assert_eq!(
                measure(&plain, Err(err(code, "fault"))).unwrap_err().code,
                code
            );
            assert_eq!(measure(&recover, Err(err(code, "fault"))).unwrap(), 7);
        }
        for code in ["E_AS_OF_UNAVAILABLE", "E_EXECUTION_LIMIT", "E_BINDING"] {
            assert_eq!(
                measure(&recover, Err(err(code, "fault"))).unwrap_err().code,
                code
            );
        }
        assert_eq!(
            measure(&recover, Ok(json!({"invalid":true})))
                .unwrap_err()
                .code,
            "E_PROVIDER"
        );
    }
}

#[test]
fn history_failure_stops_before_later_dependencies_or_actions() {
    let policy = Policy::compile(
        &["registry.yaml"],
        include_str!("../../../tests/bindings/history/input-schema.yaml"),
        |_| Ok(include_str!("../../../tests/bindings/history/registry.yaml").into()),
    )
    .unwrap();
    let rec = policy.record(json!({}), 0, &|_: &Call| {
        Err(err("E_AS_OF_UNAVAILABLE", "missing history"))
    });
    assert_eq!(rec.result.as_ref().unwrap_err().code, "E_AS_OF_UNAVAILABLE");
    assert_eq!(rec.observations.len(), 1);
    assert_eq!(rec.observations[0].call.id, "score");
    assert_eq!(policy.replay(&rec).unwrap(), rec);
    let rec = policy.record(json!({}), 0, &|c: &Call| {
        if c.id == "score" {
            Err(err("E_TIMEOUT", "timeout"))
        } else {
            Ok(json!({"found":true,"value":1}))
        }
    });
    assert_eq!(rec.observations.len(), 2);
    assert_eq!(rec.observations[1].call.id, "later");
    let result = rec.result.unwrap();
    assert_eq!(result["set"]["score"], 8);
    assert_eq!(result["actions"], json!([{"action":"PUBLISH_SCORE"}]));
}

#[test]
fn elapsed_uses_the_full_instant_before_truncating() {
    for (unit, whole, fractional) in [
        ("MINUTES", "23:59:00", "23:59:00.001"),
        ("HOURS", "23:00:00", "23:00:00.001"),
        ("DAYS", "00:00:00", "00:00:00.001"),
    ] {
        let p = metric(&TEMPORAL.replace("MINUTES", unit)).unwrap();
        for (time, value) in [(whole, 1), (fractional, 0)] {
            let row = json!([{"id":1,"event_timestamp":format!("2025-12-31T{time}Z")}]);
            assert_eq!(measure(&p, Ok(row)).unwrap(), value);
        }
    }
    let p = metric(TEMPORAL).unwrap();
    for (time, value) in [("23:59:00.900", 0), ("23:58:59.999", 1)] {
        let row = json!([{"id":1,"event_timestamp":format!("2025-12-31T{time}Z")}]);
        assert_eq!(measure(&p, Ok(row)).unwrap(), value);
    }
    assert_eq!(
        measure(
            &p,
            Ok(json!([{"id":1,"event_timestamp":"2026-01-01 00:01:00.001"}]))
        )
        .unwrap(),
        -1
    );
}

#[test]
fn aggregates_are_permutation_invariant() {
    for (method, expected) in [
        ("SUM", 1.0),
        ("AVG", 1.0 / 3.0),
        ("STDDEV", (2e32_f64 / 3.).sqrt()),
    ] {
        let p = metric(&format!(
            "{AGG}\n      method: {method}\n      field: amount"
        ))
        .unwrap();
        let xs = [1e16, 1.0, -1e16];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let rows = order.map(|i| json!({"id":1,"amount":xs[i]}));
            assert_eq!(measure(&p, Ok(json!(rows))).unwrap(), json!(expected));
        }
    }
    let p = metric(&format!("{AGG}\n      method: SUM\n      field: n")).unwrap();
    let m = 9007199254740991i64;
    let rows = |ns: &[i64]| Value::Array(ns.iter().map(|n| json!({"id":1,"n":n})).collect());
    assert_eq!(measure(&p, Ok(rows(&[m, 2, -m]))).unwrap(), 2);
    assert_eq!(
        measure(&p, Ok(rows(&[m, 2]))).unwrap_err().code,
        "E_NUMBER_OVERFLOW"
    );
}

#[test]
fn predicates_distinguish_missing_null_and_present_fields() {
    let rows = json!([{"id":1},{"id":1,"status":null},{"id":1,"status":"paid","delta":-9}]);
    let make = |expr: &str| {
        metric(&format!("    aggregate:\n      method: COUNT\n      where:\n        all:\n          - id == 1\n          - {expr}"))
    };
    for expr in [
        "status == null",
        "status != null",
        "status != 'other'",
        "status not in ['other']",
        "status contains 'aid'",
        "status not contains 'refund'",
        "status matches '^p'",
        "delta > -10",
    ] {
        assert_eq!(
            measure(&make(expr).unwrap(), Ok(rows.clone())).unwrap(),
            1,
            "{expr}"
        );
    }
    let tags = json!([{"id":1,"tags":[1, 2]}, {"id":1,"tags":[]}, {"id":1,"tags":null}, {"id":1}]);
    for expr in ["tags contains facts.n", "tags not contains 1"] {
        assert_eq!(
            measure(&make(expr).unwrap(), Ok(tags.clone())).unwrap(),
            1,
            "{expr}"
        );
    }
    assert!(make("status regex 'x'").is_err());
    assert!(make("status > null").is_err());
    assert!(metric("    lookup:\n      where: id == ${facts.n}").is_err());
    metric("    lookup:\n      where: id == 'id-${facts.n}'").unwrap();
}

#[test]
fn direct_match_guarantees_only_writes_of_that_rule() {
    let p = compile(BASE).unwrap();
    for (n, outcome) in [(1, "REVIEW"), (0, "PASS")] {
        assert_eq!(
            p.execute(json!({"n":n}), 0, &Unbound).unwrap()["outcome"],
            outcome
        );
    }
    for cond in [
        "{not: [results.check.matched]}",
        "results.check.matched == false",
        "'true'",
    ] {
        assert_eq!(
            compile(&BASE.replace("results.check.matched", cond))
                .unwrap_err()
                .code,
            "E_INVALID_REF"
        );
    }
    let guarded = BASE.replace("rule: large,", "rule: large, when: facts.n > 5,");
    assert_eq!(compile(&guarded).unwrap_err().code, "E_INVALID_REF");
    compile(&guarded.replace(
        "results.check.matched",
        "{all: [results.check.status == 'COMPLETED', results.check.matched]}",
    ))
    .unwrap();
}

#[test]
fn validate_reports_language_errors_under_one_of() {
    for bad in ["${}", "${   }", "${facts.n", "${a + {b}}"] {
        let e = validate(&BASE.replace("500", &format!("'{bad}'"))).unwrap_err();
        assert_eq!(e.code, "E_INVALID_EXPRESSION");
        assert_eq!(e.field, "/rule/set/vars.limit");
        assert_eq!(e.operation, "validate");
    }
    let e = validate(&BASE.replace("facts.n > 0", "{nott: ['true']}")).unwrap_err();
    assert_eq!(e.code, "E_UNKNOWN_FIELD");
    assert_eq!(e.field, "/rule/when/nott");
}

#[test]
fn defaults_are_checked_even_when_overridden() {
    let src = BASE.replace(
        "  step:\n",
        "  step:\n    - {id: fetch, service: db.get, params: {id: 3}, next: check}\n",
    );
    for entry in [BASE, src.as_str()] {
        let doc=format!("{entry}service:\n  - id: db\n    from: db\n    operation:\n      - id: get\n        params: {{id: \"${{EXPR}}\"}}\n");
        for expr in [
            "unknown_ns.foo",
            "results.check.matched",
            "1 + true",
            "vars.undeclared",
        ] {
            assert!(compile(&doc.replace("EXPR", expr)).is_err(), "{expr}");
        }
        let error = compile(&doc.replace("EXPR", "facts.missing")).unwrap_err();
        assert_eq!(error.field, "/service/0/operation/0/params/id");
        compile(&doc.replace("EXPR", "service.previous.id")).unwrap();
        compile(&doc.replace("EXPR", "vars.limit")).unwrap();
    }
}

#[test]
fn explicit_mapped_fallback_shape_is_checked_before_compilation() {
    let doc="service:\n  - id: db\n    from: db\n    operation:\n      - id: get\n        response:\n          fields: {risk: NUMBER}\n          fallback: ";
    for value in [
        "0",
        "{}",
        "[]",
        "{on: [TIMEOUT], value: 0}",
        "{on: [TIMEOUT], value: {}}",
    ] {
        assert_eq!(
            validate(&format!("{doc}{value}")).unwrap_err().operation,
            "validate"
        );
    }
    for value in ["null", "{risk: 0}", "{on: [TIMEOUT], value: {risk: 0}}"] {
        validate(&format!("{doc}{value}")).unwrap();
    }
}

#[test]
fn version_selection_precedes_shape_checks_in_both_orders() {
    for roots in [["bad.yaml", "entry.yaml"], ["entry.yaml", "bad.yaml"]] {
        let e = Policy::compile(&roots, INPUT, |s| {
            Ok(if s == "bad.yaml" {
                "rule: {id: bad}".into()
            } else {
                BASE.replace("0.1", "0.2")
            })
        })
        .unwrap_err();
        assert_eq!(e.code, "E_INVALID_VERSION");
        assert_eq!(e.source, "entry.yaml");
    }
}

#[test]
fn request_numeric_types_are_selected_by_the_contract() {
    let input="name: demo\nfields:\n  n: {type: INTEGER, required: true}\n  obj: {type: OBJECT, required: true, fields: {ids: {type: ARRAY, items: INTEGER, required: true}, rate: {type: NUMBER, required: true}}}";
    let p = Policy::compile(&["entry.yaml"], input, |_| Ok(BASE.into())).unwrap();
    let record = |n: Value| p.record(json!({"n":n,"obj":{"ids":[n],"rate":1}}), 0, &Unbound);
    for token in [
        "100000",
        "100000.0",
        "1e5",
        "-0.0",
        "9007199254740991.0",
        "-9007199254740991",
    ] {
        let r = record(serde_json::from_str(token).unwrap());
        assert!(r.result.is_ok());
        assert!(r.facts["n"].is_i64());
        assert_eq!(r.facts["obj"]["ids"][0], r.facts["n"]);
        assert!(r.facts["obj"]["rate"].is_f64());
        assert_eq!(p.replay(&r).unwrap(), r);
    }
    for n in [
        json!(1.5),
        json!("1"),
        json!(9007199254740992i64),
        json!(-9007199254740992.0),
    ] {
        assert_eq!(record(n).result.unwrap_err().code, "E_INPUT_SCHEMA");
    }
}

#[test]
fn feature_depth_uses_longest_path_in_both_naming_orders() {
    for depth in [128, 129] {
        for reverse in [false, true] {
            let name = |i: usize| format!("x{:03}", if reverse { depth - i } else { i });
            let mut doc =
                BASE.replace("facts.n > 0", &format!("feature.{} > 0", name(0))) + "feature:\n";
            for i in 0..depth {
                let value = if i + 1 == depth {
                    "1".into()
                } else {
                    format!("feature.{}", name(i + 1))
                };
                doc.push_str(&format!("  - {{id: {}, expression: '{value}'}}\n", name(i)));
            }
            if depth == 128 {
                let policy = compile(&doc).unwrap();
                let decision = policy.execute(json!({"n":1}), 0, &Unbound).unwrap();
                assert_eq!(decision["outcome"], "REVIEW");
            } else {
                assert_eq!(compile(&doc).unwrap_err().code, "E_INVALID_GRAPH");
            }
        }
    }
}

#[test]
fn variable_declarations_do_not_depend_on_caller_or_traversal_order() {
    let read = BASE.replace(
        "  step:\n",
        "  step:\n    - {id: early, rule: reader, next: check}\n",
    );
    let read=read+"---\nrule: {id: reader, name: Read, when: {all: [exists(vars.limit.sub), vars.limit.sub == 1]}}\n";
    assert_eq!(compile(&read).unwrap_err().code, "E_INVALID_REF");
    let other = BASE.replace(
        "registry: [",
        "registry: [{when: facts.n < 0, pipeline: other}, ",
    ) + r#"---
pipeline:
  id: other
  name: "Other"
  step: [{id: write, rule: label, next: end}]
  decision: [{default: true, results: {outcome: PASS}}]
rule: {id: label, name: Label, when: "true", set: {vars.limit: "high"}}
"#;
    assert_eq!(compile(&other).unwrap_err().code, "E_TYPE");
    for (read, write) in [("a", "b"), ("b", "a")] {
        let doc = format!(
            r#"codel: "0.1"
registry: [{{when: "true", pipeline: p}}]
pipeline:
  id: p
  name: "Router"
  step:
    - id: choose
      route: [{{when: facts.n > 0, next: {read}}}, {{default: true, next: {write}}}]
    - {{id: {read}, rule: test, next: end}}
    - {{id: {write}, service: stock.get, output: vars.stock, next: end}}
  decision: [{{default: true, results: {{outcome: PASS}}}}]
service: [{{id: stock, from: stock, operation: [{{id: get}}]}}]
rule: {{id: test, name: Read, when: exists(vars.stock)}}
"#
        );
        compile(&doc).unwrap();
    }
}

#[test]
fn integer_configuration_does_not_relax_payload_limits() {
    for spelling in ["2", "2.0", "2e0", "18446744073709551615"] {
        let list =
            format!("list: [{{id: names, from: names, cache_ttl: {spelling}, reload_interval: {spelling}}}]");
        let service = format!("service: [{{id: api, from: api, timeout_ms: {spelling}, operation: [{{id: get, timeout_ms: {spelling}}}]}}]");
        assert!(validate(&list).is_err());
        assert!(validate(&service).is_err());
    }
    for spelling in ["2.1", "18446744073709551616"] {
        assert!(validate(&format!(
            "list: [{{id: names, from: names, cache_ttl: {spelling}}}]"
        ))
        .is_err());
    }
    assert!(validate(
        "service: [{id: api, from: api, operation: [{id: get, params: {timeout_ms: 18446744073709551615}}]}]"
    )
    .is_err());
}

#[test]
fn variable_null_guards_refine_only_the_non_null_branch() {
    for guard in [
        "vars.limit != null",
        "{all: [null != vars.limit, vars.limit > 0]}",
        "{not: [vars.limit == null]}",
        "{not: [{any: [null == vars.limit, vars.limit <= 0]}]}",
        "{all: [vars.limit != null, vars.limit > 0]}",
    ] {
        let p = compile(&BASE.replace("results.check.matched", guard)).unwrap();
        for n in [0, 1] {
            let rec = p.record(json!({"n":n}), 0, &Unbound);
            let result = rec.result.as_ref().unwrap();
            if n == 0 {
                assert_eq!(result["outcome"], "PASS", "{guard}");
            } else {
                assert_eq!(result["set"]["limit"], 500, "{guard}");
            }
            assert_eq!(p.replay(&rec).unwrap(), rec);
        }
    }
    for invalid in [
        "vars.unknown == null",
        "vars.limit.amount != null",
        "vars.limit > 0",
        "vars.limit + 1 != null",
        "{all: [vars.limit == null, vars.limit > 0]}",
        "{any: [vars.limit != null, vars.limit > 0]}",
        "null == vars.limit",
    ] {
        let error = compile(&BASE.replace("results.check.matched", invalid)).unwrap_err();
        assert_eq!(error.code, "E_INVALID_REF", "{invalid}");
    }
    let optional = INPUT.replace("required: true", "required: false");
    let doc = BASE.replace("facts.n > 0", "facts.n != null");
    let error = Policy::compile(&["registry.yaml"], &optional, |_| Ok(doc.clone())).unwrap_err();
    assert_eq!(error.code, "E_INVALID_REF");
}

#[test]
fn pushed_count_matches_rows_and_replays_without_source_data() {
    let count = metric(
        "    aggregate:\n      method: COUNT\n      window: 1h\n      where: {all: [id == 1, status == \"failed\"]}"
    ).unwrap();
    let rows = json!([
        {"id":1,"status":"failed","event_timestamp":"2025-12-31T22:59:59Z"},
        {"id":1,"status":"failed","event_timestamp":"2025-12-31T23:00:00Z"},
        {"id":1,"status":"failed","event_timestamp":"2025-12-31T23:59:59Z"},
        {"id":1,"status":"failed","event_timestamp":"2026-01-01T00:00:00Z"},
        {"id":1,"status":"success","event_timestamp":"2025-12-31T23:00:00Z"}
    ]);
    let result = measure(&count, Ok(rows)).unwrap();
    assert_eq!(result, 2);
    let pushed = json!({"aggregate":"COUNT","value":2});
    assert_eq!(measure(&count, Ok(pushed.clone())).unwrap(), result);
    for bad in [
        json!(-1),
        json!(1.5),
        json!("2"),
        json!(null),
        json!(9007199254740992u64),
    ] {
        assert!(measure(&count, Ok(json!({"aggregate":"COUNT","value":bad}))).is_err());
    }
    let sum = metric(&format!("{AGG}\n      method: SUM\n      field: amount")).unwrap();
    assert!(measure(&sum, Ok(pushed)).is_err());
}
