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
    - when: feature.x == null
      results: {{outcome: HOLD}}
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
    let rec = policy.record(json!({"n":1}), 1767225600, &|call: &Call| {
        let data = response.clone()?;
        if call.kind == "feature" && data.is_array() {
            return Ok(json!({"timestamp":"event_timestamp","rows":data}));
        }
        Ok(data)
    });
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
    let rows = json!([{"id":1,"event_timestamp":0,"x":4},{"id":2,"x":100},{"id":1,"event_timestamp":0,"x":7}]);
    assert_eq!(measure(&sum, Ok(rows)).unwrap(), 11);
}

#[test]
fn feature_absence_returns_null_and_errors_stop_evaluation() {
    for source in [TEMPORAL, LOOKUP] {
        let plain = metric(source).unwrap();
        for removed in ["7", "null", "false", "{}", "[]"] {
            assert!(metric(&format!("{source}\n    fallback: {removed}")).is_err());
        }
        for code in [
            "E_PROVIDER",
            "E_TRANSPORT",
            "E_TIMEOUT",
            "E_AS_OF_UNAVAILABLE",
            "E_EXECUTION_LIMIT",
            "E_BINDING",
            "E_TYPE",
        ] {
            assert_eq!(
                measure(&plain, Err(err(code, "fault"))).unwrap_err().code,
                code
            );
        }
        assert_eq!(
            measure(&plain, Ok(json!({"invalid":true})))
                .unwrap_err()
                .code,
            "E_PROVIDER"
        );
    }
    let lookup = metric(LOOKUP).unwrap();
    for response in [json!({"found":false}), json!({"found":true,"value":null})] {
        assert_eq!(measure(&lookup, Ok(response)).unwrap(), Value::Null);
    }
    for x in [json!(0), json!(false), json!("")] {
        assert_eq!(
            measure(&lookup, Ok(json!({"found":true,"value":x}))).unwrap(),
            x
        );
    }
    let age = metric(TEMPORAL).unwrap();
    for rows in [json!([]), json!([{"id":2,"event_timestamp":0}])] {
        assert_eq!(measure(&age, Ok(rows)).unwrap(), Value::Null);
    }
    for rows in [json!([{"id":1}]), json!([{"id":1,"event_timestamp":"bad"}])] {
        assert_eq!(measure(&age, Ok(rows)).unwrap_err().code, "E_PROVIDER");
    }
}

#[test]
fn legacy_expression_declarations_warn_and_normalize_like_compact_source() {
    let compact = BASE.to_owned() + "feature: [{id: total, expression: \"facts.n * 2\"}]\n";
    let current = compile(&compact).unwrap();
    let catalog = current.feature_catalog(None);
    let def = &catalog["total"]["definition"];
    assert_eq!(def["type"], "EXPRESSION");
    assert_eq!(def["method"], "EXPRESSION");
    let code = "deprecated_expression_feature";
    assert!(!current.warnings().iter().any(|w| w["code"] == code));
    for legacy in ["type: EXPRESSION", "type: EXPRESSION, method: EXPRESSION"] {
        let p = compile(&compact.replace("id: total,", &format!("id: total, {legacy},"))).unwrap();
        assert_eq!(p.feature_catalog(None), catalog);
        let warning = p.warnings().iter().find(|w| w["code"] == code).unwrap();
        assert_eq!(warning["source"], "registry.yaml");
        assert_eq!(warning["field"], "/feature/0");
        assert_eq!(
            warning["suggestion"],
            json!({"id":"total","expression":"facts.n * 2"})
        );
        assert_eq!(
            p.feature_values(&["total"], json!({"n":6}), 0, &Unbound)
                .unwrap()["total"],
            12
        );
    }
    assert!(compile(&compact.replace("id: total,", "id: total, method: EXPRESSION,")).is_err());
}

#[test]
fn aggregate_return_types_follow_the_input_even_for_whole_numbers() {
    for method in [
        "COUNT",
        "DISTINCT",
        "MIN",
        "MAX",
        "SUM",
        "AVG",
        "STDDEV",
        "MEDIAN",
        "PERCENTILE",
    ] {
        let p = metric(&format!(
            "{AGG}\n      method: {method}\n      field: amount"
        ))
        .unwrap();
        let count = matches!(method, "COUNT" | "DISTINCT");
        let empty = measure(&p, Ok(json!([]))).unwrap();
        assert_eq!(empty, if count { json!(0) } else { Value::Null });
        let null = measure(&p, Ok(json!([{"id":1,"amount":null,"event_timestamp":0}]))).unwrap();
        assert_eq!(
            null,
            match method {
                "COUNT" => json!(1),
                "DISTINCT" => json!(0),
                _ => Value::Null,
            }
        );
        for ty in ["INTEGER", "NUMBER"] {
            let data = json!({"timestamp":"at","input_type":ty,"rows":[{"id":1,"amount":4,"at":0},{"id":1,"amount":4,"at":1}]});
            let v = measure(&p, Ok(data)).unwrap();
            let integral = count || (ty == "INTEGER" && matches!(method, "MIN" | "MAX" | "SUM"));
            assert_eq!(v.is_i64(), integral, "{method} of {ty}: {v}");
            assert_eq!(v.is_f64(), !integral, "{method} of {ty}: {v}");
        }
        if matches!(method, "AVG" | "STDDEV" | "MEDIAN" | "PERCENTILE") {
            assert!(measure(&p, Ok(json!({"aggregate":method,"value":4})))
                .unwrap()
                .is_f64());
        }
    }
}

#[test]
fn interpolation_does_not_overflow_between_finite_endpoints() {
    for (method, expected) in [
        ("MEDIAN", 0.0),
        ("PERCENTILE\n      percentile: 0", -1e308),
        ("PERCENTILE\n      percentile: 50", 0.0),
        ("PERCENTILE\n      percentile: 100", 1e308),
    ] {
        let p = metric(&format!(
            "{AGG}\n      method: {method}\n      field: amount"
        ))
        .unwrap();
        for (low, want) in [(-1e308, expected), (1e308, 1e308)] {
            let rows = json!([{"id":1,"amount":low,"event_timestamp":0},{"id":1,"amount":1e308,"event_timestamp":1}]);
            assert_eq!(measure(&p, Ok(rows)).unwrap(), json!(want));
        }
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
    for code in [
        "E_AS_OF_UNAVAILABLE",
        "E_TIMEOUT",
        "E_TRANSPORT",
        "E_PROVIDER",
    ] {
        let rec = policy.record(json!({}), 0, &|_: &Call| Err(err(code, "unavailable")));
        assert_eq!(rec.result.as_ref().unwrap_err().code, code);
        assert_eq!(rec.observations.len(), 1);
        assert_eq!(rec.observations[0].call.id, "score");
        assert_eq!(policy.replay(&rec).unwrap(), rec);
    }
    let rec = policy.record(json!({}), 0, &|_: &Call| Ok(json!({"found":false})));
    assert_eq!(rec.observations.len(), 1);
    assert_eq!(rec.result.unwrap(), json!({"outcome":"HOLD"}));
    let rec = policy.record(json!({}), 0, &|_: &Call| {
        Ok(json!({"found":true,"value":4}))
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
            let rows = order.map(|i| json!({"id":1,"event_timestamp":0,"amount":xs[i]}));
            assert_eq!(measure(&p, Ok(json!(rows))).unwrap(), json!(expected));
        }
    }
    let p = metric(&format!("{AGG}\n      method: SUM\n      field: n")).unwrap();
    let m = 9007199254740991i64;
    let rows = |ns: &[i64]| {
        Value::Array(
            ns.iter()
                .map(|n| json!({"id":1,"event_timestamp":0,"n":n}))
                .collect(),
        )
    };
    assert_eq!(measure(&p, Ok(rows(&[m, 2, -m]))).unwrap(), 2);
    assert_eq!(
        measure(&p, Ok(rows(&[m, 2]))).unwrap_err().code,
        "E_NUMBER_OVERFLOW"
    );
}

#[test]
fn predicates_distinguish_missing_null_and_present_fields() {
    let rows = json!([{"id":1,"event_timestamp":0},{"id":1,"event_timestamp":0,"status":null},{"id":1,"event_timestamp":0,"status":"paid","delta":-9}]);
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
    let tags = json!([{"id":1,"event_timestamp":0,"tags":[1, 2]}, {"id":1,"event_timestamp":0,"tags":[]}, {"id":1,"event_timestamp":0,"tags":null}, {"id":1,"event_timestamp":0}]);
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
fn step_parameters_are_checked_in_the_caller() {
    let src = BASE.replace(
        "  step:\n",
        "  step:\n    - {id: fetch, service: db.get, params: {id: \"${EXPR}\"}, next: check}\n",
    );
    compile(&src.replace("EXPR", "facts.n")).unwrap();
    for expr in [
        "unknown_ns.foo",
        "results.check.matched",
        "1 + true",
        "vars.undeclared",
        "facts.missing",
        "service.previous.id",
    ] {
        assert!(compile(&src.replace("EXPR", expr)).is_err(), "{expr}");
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

#[test]
fn formulas_check_non_null_operands_before_propagating_null() {
    for formula in [
        "feature.label + disabled",
        "disabled + feature.label",
        "min(label, disabled)",
        "min(disabled, label)",
        "max(feature.label, disabled)",
        "max(disabled, feature.label)",
    ] {
        let doc = format!(
            r#"{BASE}feature:
  - {{id: result, expression: "{formula}"}}
  - {{id: disabled, enabled: false, expression: "2"}}
  - {{id: label, from: profiles, lookup: {{where: id == facts.n}}}}
"#
        );
        let policy = compile(&doc).unwrap();
        let read = |v: Value| {
            policy.feature_values(&["result"], json!({"n":1}), 0, &|_: &Call| {
                Ok(json!({"found":true,"value":v}))
            })
        };
        for bad in [json!("x"), json!(true)] {
            assert_eq!(read(bad).unwrap_err().code, "E_TYPE", "{formula}");
        }
        for valid in [json!(null), json!(2)] {
            assert_eq!(read(valid).unwrap()["result"], Value::Null, "{formula}");
        }
    }
}

#[test]
fn computed_maps_stop_at_the_first_ascii_key_before_later_reads() {
    let source = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
feature:
  - {id: late, from: profiles, lookup: {where: id == facts.n}}
pipeline:
  id: p
  STEP
  decision:
    - default: true
      results:
        outcome: PASS
        RESULT
RESOURCE
"#;
    for (step, result, resource) in [
        (
            "step: [{id: check, rule: r, next: end}]",
            "",
            r#"rule: {id: r, when: "true", set: {vars.z: "${feature.late}", vars.b: "${sqrt(-1)}", vars.a: "${1/0}"}}"#,
        ),
        (
            "step: [{id: check, table: t, next: end}]",
            "",
            r#"table:
  id: t
  inputs: [facts.n]
  outputs: [vars.z, vars.b, vars.a]
  rows: [['> 0', "${feature.late}", "${sqrt(-1)}", "${1/0}"]]
  default: {vars.z: "${feature.late}", vars.b: "${sqrt(-1)}", vars.a: "${1/0}"}"#,
        ),
        (
            "",
            r#"set: {z: "${feature.late}", b: "${sqrt(-1)}", a: "${1/0}"}"#,
            "",
        ),
        (
            "",
            r#"actions: [{action: send, to: queue, params: {z: "${feature.late}", b: "${sqrt(-1)}", a: "${1/0}"}}]"#,
            "",
        ),
    ] {
        let doc = source
            .replace("STEP", step)
            .replace("RESULT", result)
            .replace("RESOURCE", resource);
        let policy = compile(&doc).unwrap_or_else(|e| panic!("{e}\n{doc}"));
        for n in [0, 1] {
            let record = policy.record(json!({"n":n}), 0, &Unbound);
            assert_eq!(
                record.result.as_ref().unwrap_err().code,
                "E_DIVISION_BY_ZERO",
                "{doc}"
            );
            assert!(record.observations.is_empty());
            if resource.starts_with("rule:") {
                assert_eq!(
                    record.result.as_ref().unwrap_err().field,
                    "/rule/set/vars.a"
                );
            }
            assert_eq!(policy.replay(&record).unwrap(), record);
        }
        let reads = doc.replace("sqrt(-1)", "feature.middle").replace("1/0", "feature.first")
            .replace("feature:\n", "feature:\n  - {id: first, from: profiles, lookup: {where: id == facts.n}}\n  - {id: middle, from: profiles, lookup: {where: id == facts.n}}\n");
        let ordered = compile(&reads).unwrap();
        let record = ordered.record(json!({"n":1}), 0, &|_: &Call| {
            Ok(json!({"found":true,"value":1}))
        });
        record.result.as_ref().unwrap();
        assert_eq!(
            record
                .observations
                .iter()
                .map(|o| o.call.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "middle", "late"]
        );
    }
}

#[test]
fn graph_coverage_and_repeated_model_reads_use_one_call_per_step() {
    let doc = r#"codel: "0.1"
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  step:
    - {id: authors, graph: network, start: facts.n, hops: 2, next: score}
    - {id: score, model: scoring, params: {n: "${facts.n}"}, next: end}
  decision:
    - when:
        all:
          - results.authors.status == "COMPLETED"
          - graph.authors.complete
          - graph.authors.count >= 2
          - results.score.status == "COMPLETED"
          - model.score.value > 1
      results: {outcome: PASS, set: {v: "${model.score.value}"}}
    - default: true
      results: {outcome: HOLD}
"#;
    let policy = compile(doc).unwrap();
    for (graph, outcome) in [
        (Err(err("E_TIMEOUT", "timeout")), "HOLD"),
        (Ok(json!({"complete":false})), "HOLD"),
        (Ok(json!({"complete":true,"count":2})), "PASS"),
    ] {
        let rec = policy.record(json!({"n":3}), 0, &|c: &Call| match c.kind.as_str() {
            "graph" => graph.clone(),
            "model" => Ok(json!({"value":2})),
            _ => panic!("unexpected call"),
        });
        assert_eq!(rec.result.as_ref().unwrap()["outcome"], outcome);
        assert_eq!(
            rec.observations
                .iter()
                .map(|o| o.call.kind.as_str())
                .collect::<Vec<_>>(),
            ["graph", "model"]
        );
        assert_eq!(policy.replay(&rec).unwrap(), rec);
    }
}

#[test]
fn imported_rule_diagnostics_keep_the_definition_and_caller() {
    let (entry, _) = BASE.split_once("\nrule:").unwrap();
    let root = entry.replace("registry:", "import: {rules: [checks.yaml]}\nregistry:");
    for (condition, code) in [
        ("facts.unknown > 1", "E_INVALID_REF"),
        ("1 + true > 1", "E_TYPE"),
        ("1 / 0 > 1", "E_DIVISION_BY_ZERO"),
    ] {
        for (prefix, path) in [("", "/rule/when"), ("- ", "/rule/0/when")] {
            let rule = format!(
                "rule:\n  {prefix}{{id: large, when: '{condition}', set: {{vars.limit: 500}}}}"
            );
            let compiled = Policy::compile(&["registry.yaml"], INPUT, |name| {
                Ok(if name == "checks.yaml" {
                    rule.clone()
                } else {
                    root.clone()
                })
            });
            let error = if code == "E_DIVISION_BY_ZERO" {
                compiled
                    .unwrap()
                    .execute(json!({"n":1}), 0, &Unbound)
                    .unwrap_err()
            } else {
                compiled.unwrap_err()
            };
            assert_eq!(error.code, code, "{error}");
            assert_eq!(error.source, "checks.yaml", "{error}");
            assert_eq!(error.field, path, "{error}");
            assert!(
                error.message.contains("registry.yaml ->") || error.message.contains("p ->"),
                "{error}"
            );
        }
    }
}

#[test]
fn temporal_selects_earliest_matching_instant_and_replays() {
    let p = metric(TEMPORAL).unwrap();
    let rows = json!([{"id":1,"event_timestamp":1767225540},{"id":2,"event_timestamp":1},
                     {"id":1,"event_timestamp":1767225420}]);
    assert_eq!(measure(&p, Ok(rows)).unwrap(), 3);
    assert_eq!(
        measure(&p, Ok(json!([{"id":1,"event_timestamp":1767225661}]))).unwrap(),
        -1
    );
}

#[test]
fn expression_feature_source_omits_internal_selectors() {
    let p = compile(&(BASE.to_owned() + "feature: [{id: total, expression: 'facts.n * 2'}]\n"))
        .unwrap();
    assert!(p
        .warnings()
        .iter()
        .all(|w| w["code"] != "deprecated_expression_feature"));
    let fields = p.feature_catalog(None);
    assert_eq!(fields["total"]["definition"]["type"], "EXPRESSION");
    assert_eq!(fields["total"]["definition"]["method"], "EXPRESSION");
    assert_eq!(
        p.feature_values(&["total"], json!({"n":3}), 0, &Unbound)
            .unwrap()["total"],
        6
    );
}

#[test]
fn method_alone_is_not_a_legacy_expression_declaration() {
    let src = "feature: [{id: total, method: EXPRESSION, expression: 'facts.n * 2'}]";
    assert!(validate(src).is_err());
    assert!(compile(&(BASE.to_owned() + src)).is_err());
}

#[test]
fn null_comparisons_accept_literals_and_keep_lookup_errors_visible() {
    for (expr, expected) in [
        ("null >= 10000", false),
        ("0 <= null", false),
        ("null < null", false),
        ("null == null", true),
        ("null != null", false),
        ("null != 0", true),
    ] {
        let policy = compile(&BASE.replace("facts.n > 0", expr)).unwrap();
        let value = policy.execute(json!({"n":1}), 0, &Unbound).unwrap();
        assert_eq!(value["outcome"] == "REVIEW", expected, "{expr}");
    }
    for expr in ["null > true", "null + true > 0", "null", "null == [1]"] {
        assert!(
            compile(&BASE.replace("facts.n > 0", expr)).is_err(),
            "{expr}"
        );
    }
    let source = format!(
        "{}\nfeature:\n  - id: x\n    from: orders\n{LOOKUP}\n",
        BASE.replace("facts.n > 0", "feature.x >= 10000")
    );
    let policy = compile(&source).unwrap();
    let (record, details) =
        policy.record_detailed(json!({"n":1}), 0, &|_: &Call| Ok(json!({"found":false})));
    assert_eq!(record.result.as_ref().unwrap()["outcome"], "PASS");
    assert_eq!(policy.replay(&record).unwrap(), record);
    let condition = &details.pipeline["steps"][0]["rule"]["conditions"][0];
    assert_eq!(condition.get("left"), Some(&Value::Null));
    assert_eq!(condition["result"], false);
    let policy = compile(&source.replace("feature.x >= 10000", "null >= feature.x")).unwrap();
    assert_eq!(
        policy
            .execute(json!({"n":1}), 0, &|_: &Call| Err(err("E_TIMEOUT", "late")))
            .unwrap_err()
            .code,
        "E_TIMEOUT"
    );
}

#[test]
fn nullable_multiplier_keeps_one_read_and_records_the_computed_threshold() {
    let source = format!(
        "{}\nfeature:\n  - id: mean\n    from: orders\n{LOOKUP}\n",
        BASE.replace("facts.n > 0", "facts.n >= (feature.mean * 5)")
    );
    let policy = compile(&source).unwrap();
    assert!(!policy
        .warnings()
        .iter()
        .any(|w| w["code"] == "W_NULLABLE_FEATURE"));
    for (mean, expected, hit) in [
        (Value::Null, Value::Null, false),
        (json!(2), json!(10), true),
    ] {
        let (record, details) = policy.record_detailed(json!({"n":10}), 0, &|_: &Call| {
            Ok(json!({"found":true,"value":mean}))
        });
        assert_eq!(record.result.as_ref().unwrap()["outcome"] == "REVIEW", hit);
        assert_eq!(record.observations.len(), 1);
        assert_eq!(policy.replay(&record).unwrap(), record);
        let guard = &details.pipeline["steps"][0]["rule"]["conditions"][0];
        assert_eq!(guard.get("right"), Some(&expected));
        assert_eq!(guard["result"], hit);
    }
    let policy = compile(&source.replace("feature.mean * 5", "null * feature.mean")).unwrap();
    assert_eq!(
        policy
            .execute(json!({"n":10}), 0, &|_: &Call| Err(err(
                "E_TIMEOUT",
                "late"
            )))
            .unwrap_err()
            .code,
        "E_TIMEOUT"
    );
}

#[test]
fn detailed_operands_distinguish_null_from_an_omitted_list() {
    let source = BASE.replace(
        "facts.n > 0",
        "{all: [facts.n != null, facts.n in list.blocked]}",
    );
    let policy = compile(&source).unwrap();
    let (record, details) =
        policy.record_detailed(json!({"n":0}), 0, &|_: &Call| Ok(json!([0, 9])));
    assert_eq!(record.result.unwrap()["outcome"], "REVIEW");
    assert_eq!(record.observations.len(), 1);
    let guards = &details.pipeline["steps"][0]["rule"]["conditions"][0]["conditions"];
    assert_eq!(guards[0]["left"], 0);
    assert_eq!(guards[0].get("right"), Some(&Value::Null));
    assert_eq!(guards[1]["left"], 0);
    assert!(guards[1].get("right").is_none());
    assert_eq!(guards[1]["result"], true);
}

#[test]
fn detailed_operands_are_bounded_and_do_not_change_the_decision() {
    let input = "name: demo\nfields: {label: {type: STRING, required: true}}";
    let source = BASE.replace("facts.n > 0", "facts.label != \"\"");
    let policy = Policy::compile(&["registry.yaml"], input, |_| Ok(source.clone())).unwrap();
    let facts = json!({"label":"x".repeat(512 * 1024)});
    let (record, details) = policy.record_detailed(facts.clone(), 0, &Unbound);
    assert_eq!(record.result.as_ref().unwrap()["outcome"], "REVIEW");
    assert_eq!(record.result, policy.record(facts, 0, &Unbound).result);
    assert!(details.truncated);
    assert!(details.pipeline.to_string().len() < 512 * 1024);
}

#[test]
fn detailed_trace_starts_at_the_entry_guard_and_profile_keeps_routing() {
    let entry = r#"codel: "0.1"
import: {pipelines: [child.yaml]}
registry:
  - when: {any: ["facts.n == 0", "facts.n == 1"]}
    pipeline: child
  - when: {all: ["facts.n >= 2", "facts.n <= 8"]}
    pipeline: parent
pipeline:
  id: parent
  when: facts.n > 2
  step: [{id: inspect, pipeline: child, next: end}]
  decision:
    - when:
        all:
          - results.inspect.status == "COMPLETED"
          - results.inspect.signal == "REVIEW"
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
"#;
    let child = r#"pipeline:
  id: child
  when: facts.n < 8
  step: [{id: check, rule: large, next: end}]
  decision:
    - when: results.check.matched
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
rule:
  id: large
  when: {any: ["facts.n > 4", "facts.n == 3"]}
  set: {vars.limit: 500}
"#;
    let p = Policy::compile(&["registry.yaml"], INPUT, |path| {
        Ok(if path == "child.yaml" { child } else { entry }.into())
    })
    .unwrap();
    let facts = json!({"n":5});
    let (record, details) = p.record_detailed(facts.clone(), 0, &Unbound);
    assert_eq!(record.result.as_ref().unwrap()["outcome"], "REVIEW");
    assert_eq!(p.replay(&record).unwrap(), record);
    let parent = &details.pipeline;
    assert_eq!(parent["id"], "parent");
    assert_eq!(parent["conditions"].as_array().unwrap().len(), 1);
    assert_eq!(parent["conditions"][0]["expression"], "facts.n > 2");
    assert_eq!(parent["decision"]["outcome"], "REVIEW");
    let child = &parent["steps"][0]["pipeline"];
    assert_eq!(child["id"], "child");
    assert_eq!(child["conditions"][0]["expression"], "facts.n < 8");
    assert_eq!(
        child["decision"]["conditions"][0]["expression"],
        "results.check.matched"
    );
    let rule = &child["steps"][0]["rule"];
    assert_eq!(rule["id"], "large");
    assert_eq!(rule["matched"], true);
    let any = &rule["conditions"][0];
    assert_eq!(any["operator"], "any");
    assert_eq!(any["conditions"].as_array().unwrap().len(), 1);
    assert_eq!(any["conditions"][0]["left"], 5);
    assert_eq!(any["conditions"][0]["right"], 4);
    assert!(!parent.to_string().contains("facts.n == 3"));
    assert_eq!(parent["decision"]["conditions"][0]["operator"], "all");
    assert!(record.trace.is_empty());

    let (detailed, events, tree) =
        p.profile_detailed(facts.clone(), 0, &Unbound, &codel::Metrics::default());
    assert_eq!(tree.registry["row"], 1);
    assert_eq!(tree.registry["conditions"][0]["row"], 0);
    assert_eq!(tree.registry["conditions"][1]["row"], 1);
    let nested = &tree.pipeline["steps"][0]["pipeline"];
    assert_eq!(nested["decision"]["conditions"][0]["row"], 0);
    let group = &nested["steps"][0]["rule"]["conditions"][0];
    assert_eq!(group["conditions"].as_array().unwrap().len(), 1);
    let skip = group["skips"][0].as_u64().unwrap() as usize;
    assert_eq!(events[skip]["condition"], "facts.n == 3");
    assert_eq!(events[skip]["reason"], "short_circuit");

    let (profile, log) = p.profile(facts, 0, &Unbound, &codel::Metrics::default());
    assert_eq!(detailed, profile);
    assert_eq!(profile.result, record.result);
    assert_eq!(
        profile.trace[0],
        json!({"path":[], "event":"row", "data":1})
    );
    assert!(log
        .iter()
        .any(|e| e["kind"] == "condition" && e["scope"] == json!([]) && e["source"] == "all"));
    assert_eq!(p.replay(&profile).unwrap(), profile);

    let (skipped, guard) = p.record_detailed(json!({"n":2}), 0, &Unbound);
    assert_eq!(skipped.result.unwrap_err().code, "E_PIPELINE_SKIPPED");
    assert_eq!(guard.pipeline["conditions"][0]["result"], false);
    assert_eq!(guard.pipeline["status"], "SKIPPED");
    let (miss, empty) = p.record_detailed(json!({"n":9}), 0, &Unbound);
    assert_eq!(miss.result.unwrap_err().code, "E_NO_PIPELINE_MATCH");
    assert!(empty.pipeline.is_null());
}
