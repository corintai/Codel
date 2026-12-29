use codel::{Call, Policy, Result, Unbound, Value};
use serde_json::json;

fn compile(fields: &str, body: &str) -> Result<Policy> {
    let source = format!("codel: \"0.1\"\nregistry: [{{when: \"true\", pipeline: main}}]\n{body}");
    Policy::compile(
        &["registry.yaml"],
        &format!("name: test\nfields: {fields}"),
        |_| Ok(source.clone()),
    )
}

const PASS: &str = "pipeline: {id: main, decision: [{default: true, results: {outcome: PASS}}]}";

#[test]
fn request_tokens_are_checked_before_float_rounding() {
    let policy = compile("{n: {type: NUMBER, required: true}, nested: {type: OBJECT, required: true, fields: {a: {type: ARRAY, items: INTEGER, required: true}}}}", PASS).unwrap();
    let parse = |n: &str, i: &str| {
        let raw = format!(r#"{{"n":{n},"nested":{{"a":[0,{i}]}}}}"#);
        let facts = policy.parse_facts(raw.as_bytes())?;
        policy.execute(facts, 0, &Unbound)
    };
    for n in [
        "9007199254740992",
        "-9007199254740992",
        "18446744073709551616",
        "9999999999999999999999999999",
        "1e999",
    ] {
        assert_eq!(parse(n, "0").unwrap_err().code, "E_INPUT_SCHEMA", "{n}");
    }
    for i in [
        "99.9999999999999999",
        "1.0000000000000001",
        "1e-999",
        "-1e-99999999999999999999",
        "9007199254740992.0",
        "1010e-2",
    ] {
        assert_eq!(parse("1", i).unwrap_err().code, "E_INPUT_SCHEMA", "{i}");
    }
    for i in [
        "100.0",
        "1e2",
        "1.200e+1",
        "-1000.00e-3",
        "-0.0e-999",
        "9007199254740991",
    ] {
        parse("1e26", i).unwrap();
        parse("99.9999999999999999", i).unwrap();
    }
    for raw in [
        r#"{"facts":{"nested":{"a":[1e-999]}}}"#,
        r#"{"facts":[{},{"n":18446744073709551616}]}"#,
    ] {
        assert_eq!(
            policy
                .check_request_numbers(raw.as_bytes(), &["facts"])
                .unwrap_err()
                .code,
            "E_INPUT_SCHEMA"
        );
    }
}

#[test]
fn immutable_guard_conjunctions_survive_regrouping_but_require_all_terms() {
    let make = |guard: &str| {
        compile("{a: {type: BOOLEAN, required: true}, b: {type: BOOLEAN, required: true}, c: {type: BOOLEAN, required: true}, d: {type: BOOLEAN, required: true}}", &r#"
pipeline:
  id: main
  step: [{id: write, rule: assign, when: {all: [facts.a, facts.b]}, next: end}]
  decision:
    - when: GUARD
      results: {outcome: APPROVE, set: {x: "${vars.x}"}}
    - default: true
      results: {outcome: DECLINE}
rule: {id: assign, when: "true", set: {vars.x: 42}}
"#.replace("GUARD",guard))
    };
    for guard in [
        "{all: [facts.a, facts.b]}",
        "{all: [facts.a, facts.b, facts.c]}",
        "{all: [facts.a, facts.b, facts.c, facts.d]}",
        "{all: [facts.b, facts.c, facts.a]}",
        "facts.b && (facts.c && facts.a)",
        "facts.a && facts.c && facts.b && vars.x == 42",
    ] {
        let p = make(guard).unwrap_or_else(|e| panic!("{guard}: {e}"));
        let run = |a| {
            p.execute(json!({"a":a,"b":true,"c":true,"d":true}), 0, &Unbound)
                .unwrap()
        };
        assert_eq!(run(true)["set"]["x"], 42);
        assert_eq!(run(false)["outcome"], "DECLINE");
    }
    for guard in [
        "facts.a",
        "facts.a && (facts.c || facts.b)",
        "{any: [facts.a, facts.b]}",
        "facts.b && vars.x == 42 && facts.a",
    ] {
        assert_eq!(make(guard).unwrap_err().code, "E_INVALID_REF", "{guard}");
    }
}

#[test]
fn index_guards_are_specific_to_the_element() {
    let make = |test: &str| {
        compile(
            "{a: {type: ARRAY, items: INTEGER, required: true}}",
            &r#"
pipeline:
  id: main
  decision:
    - when: TEST
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
"#
            .replace("TEST", test),
        )
    };
    for test in [
        "facts.a[0] > 1",
        "exists(facts.a) && facts.a[0] > 1",
        "exists(facts.a[0]) && facts.a[99] > 1",
    ] {
        assert_eq!(make(test).unwrap_err().code, "E_INVALID_REF");
    }
    let p = make("exists(facts.a[0]) && facts.a[0] > 1").unwrap();
    assert_eq!(
        p.execute(json!({"a":[]}), 0, &Unbound).unwrap()["outcome"],
        "REVIEW"
    );
    assert_eq!(
        p.execute(json!({"a":[2]}), 0, &Unbound).unwrap()["outcome"],
        "APPROVE"
    );
}

#[test]
fn full_predicate_precedes_publication_and_event_time() {
    let fields =
        "{id: {type: STRING, required: true}, tags: {type: ARRAY, items: STRING, required: true}}";
    for filters in [
        "subject == facts.id, 'tag == facts.tags[0]'",
        "'tag == facts.tags[0]', subject == facts.id",
    ] {
        for op in [
            "aggregate: {method: COUNT, window: 1min",
            "temporal: {method: TIME_SINCE, unit: MINUTES",
        ] {
            let body = r#"
pipeline:
  id: main
  decision:
    - when: exists(facts.tags[0]) && feature.n >= 1
      results: {outcome: APPROVE}
    - default: true
      results: {outcome: REVIEW}
feature:
  - id: n
    from: orders
    OP, available_at: posted, where: {all: [FILTERS]}}
"#
            .replace("OP", op)
            .replace("FILTERS", filters);
            let p = compile(fields, &body).unwrap_or_else(|e| panic!("{body}: {e}"));
            let run = |row: Value| {
                p.execute(json!({"id":"x","tags":["A"]}),100,&|_: &Call| Ok(json!({"timestamp":"at","rows":[{"subject":"x","tag":"A","at":40,"posted":100},row]})))
            };
            for row in [
                json!({"subject":"x","tag":"B"}),
                json!({"subject":"y","tag":"A","posted":"bad"}),
                json!({"subject":"x","tag":"A","posted":101}),
            ] {
                assert_eq!(run(row).unwrap()["outcome"], "APPROVE");
            }
            for at in [0, 90, 100] {
                assert_eq!(
                    run(json!({"subject":"x","tag":"A","at":at}))
                        .unwrap_err()
                        .code,
                    "E_AS_OF_UNAVAILABLE"
                );
            }
            assert_eq!(
                compile(fields, &body.replace("exists(facts.tags[0]) && ", ""))
                    .unwrap_err()
                    .code,
                "E_INVALID_REF"
            );
        }
    }
}

#[test]
fn dynamic_writes_cannot_change_declared_variable_types() {
    let body = r#"
pipeline:
  id: main
  step:
    - {id: initialize, rule: init, next: check}
    - {id: check, service: store.read, next: assign}
    - {id: assign, rule: assign, when: 'results.check.status == "COMPLETED"', next: end}
  decision:
    - when: exists(vars.v)
      results: {outcome: APPROVE, set: {v: "${vars.v}"}}
    - default: true
      results: {outcome: REVIEW}
rule:
  - {id: init, when: "true", set: {vars.v: true}}
  - {id: assign, when: "true", set: {vars.v: "${service.check.v}"}}
"#;
    let table = body.replace("rule: assign", "table: assign").replace(
        r#"  - {id: assign, when: "true", set: {vars.v: "${service.check.v}"}}"#,
        r#"table:
  id: assign
  inputs: [facts.id]
  outputs: [vars.v]
  rows: [['== 1', "${service.check.v}"]]
  default: {vars.v: true}"#,
    );
    for doc in [body, &table] {
        let p = compile("{id: {type: INTEGER, required: true}}", doc).unwrap();
        let run = |v: Value| {
            p.record(json!({"id":1}), 0, &|_: &Call| {
                Ok(json!({"status":200,"body":{"v":v}}))
            })
        };
        let bad = run(json!("oops"));
        assert_eq!(bad.result.as_ref().unwrap_err().code, "E_TYPE");
        assert_eq!(p.replay(&bad).unwrap(), bad);
        assert_eq!(run(json!(false)).result.unwrap()["set"]["v"], false);
    }
}

#[test]
fn action_argument_errors_stop_before_later_expressions() {
    for later in ["1 / 0", "feature.cost", "1"] {
        let p = compile("{}", &r#"
pipeline:
  id: main
  step: [{id: check, service: store.read, next: end}]
  decision:
    - when: results.check.status == "COMPLETED"
      results: {outcome: APPROVE, actions: [{action: send, params: {z: "${LATER}", a: "${service.check.v}"}}]}
    - default: true
      results: {outcome: REVIEW}
action: [{id: send, params: {a: INTEGER, z: NUMBER}}]
feature: [{id: cost, from: products, lookup: {where: 'id == 5'}}]
"#.replace("LATER",later)).unwrap();
        let r = p.record(json!({}), 0, &|call: &Call| {
            assert_eq!(call.kind, "service");
            Ok(json!({"status":200,"body":{"v":"oops"}}))
        });
        assert_eq!(r.result.as_ref().unwrap_err().code, "E_TYPE");
        assert_eq!(r.observations.len(), 1);
        assert_eq!(p.replay(&r).unwrap(), r);
    }
}

#[test]
fn reason_visibility_is_consistent_even_for_unreachable_rows() {
    let body = r#"
pipeline:
  id: main
  decision:
    - when: "true"
      results: {outcome: DECLINE, reasons: [{code: BLOCKLIST, visibility: INTERNAL}]}
    - default: true
      results: {outcome: REVIEW, reasons: [{code: BLOCKLIST, visibility: PUBLIC}]}
"#;
    assert_eq!(compile("{}", body).unwrap_err().code, "E_INVALID_STRUCTURE");
    compile("{}", &body.replace("PUBLIC", "INTERNAL")).unwrap();
}

#[test]
fn interpolation_unicode_and_regex_are_deterministic() {
    let p = compile(
        "{}",
        r#"
pipeline:
  id: main
  decision:
    - default: true
      results:
        outcome: PASS
        set:
          text: "${1},${1.0},${-0.0},${1e-5},${1e-6},${1e15},${1e16}"
          upper: '${upper("straße")}'
          lower: '${lower("ΟΣ")}'
          trim: '${trim("　a　")}'
          digit: '${"٣" regex "^\\d$"}'
          ascii: '${"٣" regex "^[0-9]$"}'
"#,
    )
    .unwrap();
    let result = p.execute(json!({}), 0, &Unbound).unwrap();
    assert_eq!(
        result["set"],
        json!({"text":"1,1.0,0.0,0.00001,1e-6,1000000000000000.0,1e+16","upper":"STRASSE","lower":"ος","trim":"a","digit":true,"ascii":false})
    );
}

#[test]
fn fixtures_and_verification_domains_retain_original_request_tokens() {
    let p = compile("{n: {type: INTEGER, required: true}}", PASS).unwrap();
    let fixtures = codel::Fixtures::parse(
        br#"{
        "as_of":0,"calls":[],"responses":{},
        "cases":[{"name":"rounded","facts":{"n":1e-999},"calls":[],"expected":{"outcome":"PASS"}}]
    }"#,
    )
    .unwrap();
    assert_eq!(
        fixtures
            .record(&p, json!({"n":1}), None, Some("rounded"))
            .unwrap()
            .result
            .unwrap_err()
            .code,
        "E_INPUT_SCHEMA"
    );
    let suite = br#"{"schema_version":1,"as_of":0,"facts":{"n":1},"domains":{"n":[99.9999999999999999]},"assertions":[{"id":"pass","outcome":"PASS"}]}"#;
    assert_eq!(
        p.verify_domain(&[], suite, None).unwrap_err().code,
        "E_INPUT_SCHEMA"
    );
}

#[test]
fn constants_and_false_disjunctions_preserve_immutable_guard_proofs() {
    let make = |write: &str, read: &str| {
        compile(
        "{a: {type: BOOLEAN, required: true}, b: {type: BOOLEAN, required: true}, c: {type: BOOLEAN, required: true}, d: {type: BOOLEAN, required: true}}",
        &r#"
pipeline:
  id: main
  step: [{id: write, rule: assign, when: WRITE, next: end}]
  decision:
    - when: READ
      results: {outcome: APPROVE, set: {x: "${vars.x}"}}
    - default: true
      results: {outcome: DECLINE}
rule: {id: assign, when: "true", set: {vars.x: 42}}
"#.replace("WRITE", write).replace("READ",read))
    };
    let constant = r#"{all: [facts.a, "true"]}"#;
    let p = make(constant, constant).unwrap();
    assert!(!p.warnings().iter().any(|w| w["condition"] == "true"));
    let guard = "{not: [{any: [facts.a, facts.b]}]}";
    for terms in [
        "facts.a, facts.b",
        "facts.a, facts.b, facts.c",
        "facts.d, facts.b, facts.c, facts.a",
    ] {
        let p = make(guard, &format!("{{not: [{{any: [{terms}]}}]}}")).unwrap();
        for b in [false, true] {
            let r = p
                .execute(json!({"a":false,"b":b,"c":false,"d":false}), 0, &Unbound)
                .unwrap();
            assert_eq!(r["outcome"], if b { "DECLINE" } else { "APPROVE" });
        }
    }
    for weak in [
        "!facts.a",
        "!(facts.a && facts.b)",
        "!facts.a && vars.x == 42 && !facts.b",
    ] {
        assert_eq!(
            make(guard, &format!("'{weak}'")).unwrap_err().code,
            "E_INVALID_REF"
        );
    }
}

#[test]
fn batch_and_fixture_numbers_are_checked_before_any_reads() {
    let p = compile("{n: {type: INTEGER, required: true}}", PASS).unwrap();
    for token in [
        "1.5",
        "1e-999",
        "99.9999999999999999",
        "1e999",
        "-1e400",
        "18446744073709551616",
        &"9".repeat(320),
    ] {
        let batch = format!(r#"[{{"n":0}},{{"n":{token}}}]"#);
        assert_eq!(
            p.parse_facts(batch.as_bytes()).unwrap_err().code,
            "E_INPUT_SCHEMA"
        );
        let suite = r#"{"as_of":0,"responses":{},"calls":[],"cases":[
            {"name":"invalid","facts":{"n":TOKEN},"error":"E_INPUT_SCHEMA","calls":[]},
            {"name":"valid","facts":{"n":1e2},"expected":{"outcome":"PASS"},"calls":[]}
        ]}"#
        .replace("TOKEN", token);
        let check = |s: &str| {
            codel::Fixtures::parse(s.as_bytes()).unwrap().verify(
                &p,
                &json!({"n":0}),
                &json!({"outcome":"PASS"}),
                None,
            )
        };
        let records = check(&suite).unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(
            records[1].result.as_ref().unwrap_err().code,
            "E_INPUT_SCHEMA"
        );
        assert!(records[1].observations.is_empty());
        assert_eq!(p.replay(&records[1]).unwrap(), records[1]);
        if token == "1.5" {
            let mut legacy = records[1].clone();
            legacy.rejected_facts.clear();
            assert_eq!(p.replay(&legacy).unwrap(), legacy);
        }
        let mut forged = records[1].clone();
        forged.rejected_facts.insert("n".into(), "1".into());
        assert_eq!(p.replay(&forged).unwrap_err().code, "E_REPLAY");
        assert_eq!(
            check(&suite.replace("E_INPUT_SCHEMA", "E_TYPE"))
                .unwrap_err()
                .code,
            "E_FIXTURE"
        );
        assert_eq!(
            check(&suite.replace(
                r#""error":"E_INPUT_SCHEMA","calls":[]"#,
                r#""error":"E_INPUT_SCHEMA","calls":["lookup.unexpected"]"#
            ))
            .unwrap_err()
            .code,
            "E_FIXTURE"
        );
    }
}

#[test]
fn repeated_outer_conditions_prove_new_writes_but_not_weaker_branches() {
    let make = |outer: &str, step: &str, rule: &str, read: &str| {
        let doc = r#"codel: "0.1"
registry: [{when: OUTER, pipeline: main}]
pipeline:
  id: main
  step: [{id: write, rule: assign, when: STEP, next: end}]
  decision:
    - when: READ
      results: {outcome: APPROVE, set: {x: "${vars.x}"}}
    - default: true
      results: {outcome: DECLINE}
rule: {id: assign, when: RULE, set: {vars.x: 42}}
"#
        .replace("OUTER", outer)
        .replace("STEP", step)
        .replace("RULE", rule)
        .replace("READ", read);
        Policy::compile(&["registry.yaml"],"name: test\nfields: {a: {type: BOOLEAN, required: true}, b: {type: BOOLEAN, required: true}}",|_|Ok(doc.clone()))
    };
    let yes = r#""true""#;
    for (outer, guard) in [
        (yes, r#"{all: ["true"]}"#),
        ("facts.a", "facts.a"),
        ("facts.a", "{all: [facts.a]}"),
    ] {
        for (step, rule) in [(guard, yes), (yes, guard), (guard, guard)] {
            for read in [guard, yes] {
                let p = make(outer, step, rule, read).unwrap();
                assert_eq!(
                    p.execute(json!({"a":true,"b":false}), 0, &Unbound).unwrap()["set"]["x"],
                    42
                );
            }
        }
    }
    for guard in [
        "facts.b",
        r#"{all: ["false"]}"#,
        "{all: [facts.a, facts.b]}",
    ] {
        assert_eq!(
            make("facts.a", guard, yes, "facts.a").unwrap_err().code,
            "E_INVALID_REF"
        );
    }
}

#[test]
fn nested_rejection_evidence_preserves_numeric_spelling_and_structure() {
    let p=compile("{nested: {type: OBJECT, required: true, fields: {items: {type: ARRAY, items: INTEGER, required: true}}}}",PASS).unwrap();
    let template = r#"{"as_of":1,"responses":{},"calls":[],"cases":[{"name":"bad","facts":{"nested":{"items":[1,TOKEN]}},"error":"E_INPUT_SCHEMA","calls":[]}]}"#;
    for token in ["1e400", "1e-999", "99.9999999999999999"] {
        let body = template.replace("TOKEN", token);
        let suite = codel::Fixtures::parse(body.as_bytes()).unwrap();
        let r = suite
            .record(&p, json!({"nested":{"items":[1]}}), None, Some("bad"))
            .unwrap();
        assert_eq!(r.result.as_ref().unwrap_err().code, "E_INPUT_SCHEMA");
        let wire = serde_json::to_vec(&r).unwrap();
        let saved = serde_json::from_slice(&wire).unwrap();
        assert_eq!(p.replay(&saved).unwrap(), r);
        assert_eq!(p.simulate_record(&saved).unwrap().result, r.result);
        assert!(saved.rejected_facts["nested"].contains(token));
        for bad in [
            body.replace(r#""items":["#, r#""items":[],"items":["#),
            body.replace(r#""calls":[],"cases""#, r#""calls":null,"cases""#),
            body.replace(token, "1e+"),
        ] {
            assert!(codel::Fixtures::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}

#[test]
fn inherited_array_numbers_are_checked_again_after_replay() {
    let fields = "{bad: {type: INTEGER, required: true}, nested: {type: OBJECT, required: true, fields: {items: {type: ARRAY, items: NUMBER, required: true}}}}";
    let base = compile(fields, PASS).unwrap();
    let next = compile(
        &fields
            .replace("items: NUMBER", "items: INTEGER")
            .replace("type: INTEGER", "type: NUMBER"),
        PASS,
    )
    .unwrap();
    let raw = br#"{"bad":1,"nested":{"items":[1,99.9999999999999999]}}"#;
    let facts = base.parse_facts(raw).unwrap();
    let suite = codel::Fixtures::parse(br#"{"as_of":1,"responses":{},"calls":[],"cases":[{"name":"bad","facts":{"bad":1.5},"error":"E_INPUT_SCHEMA","calls":[]}]}"#).unwrap();
    for case in [None, Some("bad")] {
        let r = suite
            .record_with_source(&base, facts.clone(), None, case, Some(raw))
            .unwrap();
        assert_eq!(r.result.is_err(), case.is_some());
        let saved = serde_json::from_slice(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert_eq!(base.replay(&saved).unwrap(), r);
        let changed = base.compare_record(&next, &saved).unwrap();
        assert_eq!(changed.result.unwrap_err().code, "E_INPUT_SCHEMA");
        assert!(changed.rejected_facts["nested"].contains("99.9999999999999999"));
    }
    let exact = br#"{"bad":1,"nested":{"items":[1,100]}}"#;
    let r = suite
        .record_with_source(
            &base,
            base.parse_facts(exact).unwrap(),
            None,
            Some("bad"),
            Some(exact),
        )
        .unwrap();
    assert!(base.compare_record(&next, &r).unwrap().result.is_ok());
    let replace = codel::Fixtures::parse(br#"{"as_of":2,"responses":{},"calls":[],"cases":[{"name":"replace","facts":{"nested":{"items":[1,2]}},"expected":{"outcome":"PASS"},"calls":[]}]}"#).unwrap();
    let old = br#"{"bad":1,"nested":{"items":[1e400],"extra":1.5}}"#;
    let r = replace
        .record_json(&base, old, None, Some("replace"))
        .unwrap();
    assert!(r.result.is_ok());
    assert!(r.numeric_facts.is_empty() && r.rejected_facts.is_empty());
    assert_eq!(base.replay(&r).unwrap(), r);
    assert!(base.compare_record(&next, &r).unwrap().result.is_ok());
    assert!(replace
        .record_with_source(
            &base,
            json!({"bad":1,"other":null}),
            None,
            Some("replace"),
            Some(old)
        )
        .is_err());
    let wrong = br#"{"nested":{"items":[1,1e-999]}}"#;
    assert!(suite
        .record_with_source(&base, facts, None, None, Some(wrong))
        .is_err());
}

#[test]
fn nested_guards_and_joins_preserve_only_established_writes() {
    let compile = |entry: &str, steps: &str, resources: &str, decision: &str| {
        let doc = r#"codel: "0.1"
registry: [{when: ENTRY, pipeline: main}]
pipeline:
  id: main
  step:
STEPS
  decision:
DECISION
RESOURCES
"#
        .replace("ENTRY", entry)
        .replace("STEPS", steps)
        .replace("RESOURCES", resources)
        .replace("DECISION", decision);
        Policy::compile(&["registry.yaml"],"name: test\nfields: {a: {type: BOOLEAN, required: true}, b: {type: BOOLEAN, required: true}}",|_|Ok(doc.clone()))
    };
    let route = r#"    - id: choose
      route:
        - {when: facts.a, next: w}
        - {default: true, next: end}
    - {id: w, rule: assign, next: end}"#;
    let rule = r#"rule: [{id: assign, when: "true", set: {vars.x: 42}}]"#;
    let read = r#"    - {default: true, results: {outcome: APPROVE, set: {x: "${vars.x}"}}}"#;
    for (steps, resources) in [
        (route, rule),
        (
            "    - {id: w, ruleset: veto, next: end}",
            r#"ruleset: [{id: veto, mode: VETO, rules: [assign]}]
rule: [{id: assign, when: facts.a, set: {vars.x: 42}}]"#,
        ),
        (
            "    - {id: w, table: limits, next: end}",
            r#"table:
  id: limits
  inputs: [facts.a]
  outputs: [signal, vars.x]
  rows: [['== true', APPROVE, 42]]
  default: {signal: REVIEW}"#,
        ),
    ] {
        let p = compile("facts.a", steps, resources, read).unwrap();
        assert_eq!(
            p.execute(json!({"a":true,"b":false}), 0, &Unbound).unwrap()["set"]["x"],
            42
        );
        assert_eq!(
            compile("facts.b", steps, resources, read).unwrap_err().code,
            "E_INVALID_REF"
        );
    }
    let guarded = rule.replace("\"true\"", "facts.b");
    for steps in [
        route,
        "    - {id: w, rule: assign, when: facts.a, next: end}",
    ] {
        for pred in [
            "facts.a && facts.b",
            "facts.b && facts.a",
            "facts.a",
            "facts.b",
            "facts.a || facts.b",
        ] {
            let decision = read.replace("default: true", &format!("when: '{pred}'"))
                + "\n    - {default: true, results: {outcome: REVIEW}}";
            let policy = compile("\"true\"", steps, &guarded, &decision);
            if !pred.contains("&&") {
                assert_eq!(policy.unwrap_err().code, "E_INVALID_REF");
                continue;
            }
            let policy = policy.unwrap();
            for (a, b) in [(true, true), (true, false), (false, true), (false, false)] {
                let got = policy.execute(json!({"a":a,"b":b}), 0, &Unbound).unwrap();
                assert_eq!(got["outcome"], if a && b { "APPROVE" } else { "REVIEW" });
            }
        }
    }
}

#[test]
fn multi_exit_writes_require_all_path_conditions() {
    let fields="{a: {type: BOOLEAN, required: true}, b: {type: BOOLEAN, required: true}, c: {type: BOOLEAN, required: true}}";
    let source = r#"pipeline:
  id: main
  step:
STEPS
  decision:
    - {when: 'READ', results: {outcome: APPROVE, set: {x: "${vars.x}"}}}
    - {default: true, results: {outcome: REVIEW}}
RESOURCES"#;
    let route = r#"    - id: choose
      route:
        - {when: facts.a, next: end}
        - {when: facts.b, next: w}
        - {default: true, next: end}
    - {id: w, rule: assign, next: end}"#;
    let rule = r#"rule: [{id: assign, when: facts.c, set: {vars.x: 42}}]"#;
    for (steps, resources, read, unsafe_read) in [
        (
            r#"    - id: choose
      route:
        - {when: facts.a, next: w1}
        - {when: facts.b, next: w2}
        - {default: true, next: end}
    - {id: w1, rule: assign, next: log}
    - {id: w2, rule: assign, next: log}
    - {id: log, rule: log_it, next: end}"#,
            r#"rule:
  - {id: assign, when: facts.c, set: {vars.x: 42}}
  - {id: log_it, when: "true", set: {vars.log: 1}}"#,
            "(facts.a || facts.b) && facts.c",
            "facts.c",
        ),
        (
            "    - {id: w, ruleset: veto, next: end}",
            r#"ruleset: [{id: veto, mode: VETO, rules: [first, second, last]}]
rule:
  - {id: first, when: facts.a, set: {vars.y: 1}}
  - {id: second, when: facts.b, set: {vars.x: 42}}
  - {id: last, when: facts.c, set: {vars.y: 2}}"#,
            "!facts.a && facts.b",
            "facts.b",
        ),
        (
            "    - {id: w, table: limits, next: end}",
            r#"table:
  id: limits
  inputs: [facts.a, facts.b]
  outputs: [signal, vars.x]
  rows: [['== true', '*', APPROVE, {skip: true}], ['*', '== true', REVIEW, 42]]
  default: {signal: REVIEW}"#,
            "!facts.a && facts.b",
            "facts.b",
        ),
        (
            "    - {id: w, table: limits, next: end}",
            r#"table:
  id: limits
  inputs: [facts.a, facts.b]
  outputs: [signal, vars.x]
  rows: [['== true', '*', APPROVE, {skip: true}], ['*', '== true', REVIEW, {skip: true}]]
  default: {signal: REVIEW, vars.x: 42}"#,
            "!facts.a && !facts.b",
            "!facts.b",
        ),
        (
            route,
            rule,
            "!facts.a && facts.b && facts.c",
            "facts.b && facts.c",
        ),
        (
            route,
            rule,
            "facts.c && facts.b && !facts.a",
            "!facts.a && facts.b",
        ),
        (
            "    - {id: w, ruleset: veto, next: end}",
            r#"ruleset: [{id: veto, mode: VETO, rules: [assign, other]}]
rule:
  - {id: assign, when: facts.a, set: {vars.x: 42}}
  - {id: other, when: facts.c, set: {vars.y: 1}}"#,
            "facts.a",
            "facts.c",
        ),
        (
            "    - {id: w, table: limits, next: end}",
            r#"table:
  id: limits
  inputs: [facts.a, facts.c]
  outputs: [signal, vars.x]
  rows: [['== true', '*', APPROVE, 42], ['*', '== true', REVIEW, {skip: true}]]
  default: {signal: REVIEW}"#,
            "facts.a",
            "facts.a || facts.c",
        ),
        (
            "    - {id: w, rule: assign, when: facts.a, next: end}",
            r#"rule: [{id: assign, when: "facts.b || facts.c", set: {vars.x: 42}}]"#,
            "facts.a && facts.b",
            "facts.a",
        ),
    ] {
        let src = source
            .replace("STEPS", steps)
            .replace("RESOURCES", resources);
        assert_eq!(
            compile(fields, &src.replace("READ", unsafe_read))
                .unwrap_err()
                .code,
            "E_INVALID_REF"
        );
        let policy = compile(fields, &src.replace("READ", read)).unwrap();
        for bits in 0..8 {
            let (a, b, c) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            let got = policy
                .execute(json!({"a":a,"b":b,"c":c}), 0, &Unbound)
                .unwrap();
            let selected = if steps == route {
                !a && b && c
            } else if read == "(facts.a || facts.b) && facts.c" {
                (a || b) && c
            } else if read == "!facts.a && facts.b" {
                !a && b
            } else if read == "!facts.a && !facts.b" {
                !a && !b
            } else if read == "facts.a" {
                a
            } else {
                a && b
            };
            assert_eq!(got["outcome"], if selected { "APPROVE" } else { "REVIEW" });
            if selected {
                assert_eq!(got["set"]["x"], 42);
            }
        }
    }
}

#[test]
fn numeric_evidence_survives_chained_simulation_and_rejection() {
    let make = |ty: &str, outcome: &str| {
        let fields="{n: {type: NUM, required: true}, obj: {type: OBJECT, required: true, fields: {xs: {type: ARRAY, items: NUM, required: true}}}}".replace("NUM",ty);
        compile(&fields, &PASS.replace("PASS", outcome)).unwrap()
    };
    let a = make("NUMBER", "APPROVE");
    let b = make("NUMBER", "REVIEW");
    let last = make("INTEGER", "APPROVE");
    for (token, ok) in [
        ("99.9999999999999999", false),
        ("1e-999", false),
        ("-1e-999", false),
        ("1.5", false),
        ("1.25e2", true),
    ] {
        let raw = format!(r#"{{"n":{token},"obj":{{"xs":[1,{token}]}}}}"#);
        let mut first = a.record(a.parse_facts(raw.as_bytes()).unwrap(), 1, &Unbound);
        a.retain_record_numbers(&mut first, raw.as_bytes()).unwrap();
        let direct = a.compare_record(&last, &first).unwrap();
        assert_eq!(direct.result.is_ok(), ok);
        let roundtrip = |r: &codel::Record| {
            serde_json::from_slice::<codel::Record>(&serde_json::to_vec(r).unwrap()).unwrap()
        };
        for mid in [
            b.simulate_record(&first).unwrap(),
            a.compare_record(&b, &first).unwrap(),
            a.compare_record_strict(&b, &first).unwrap(),
        ] {
            let mid = roundtrip(&mid);
            assert_eq!(mid.numeric_facts, first.numeric_facts, "{token}");
            assert_eq!(b.replay(&mid).unwrap(), mid);
            let after = b.compare_record_strict(&last, &mid).unwrap();
            assert_eq!(after.result, direct.result);
            assert_eq!(last.replay(&after).unwrap(), after);
            if !ok {
                assert_eq!(after.result.as_ref().unwrap_err().code, "E_INPUT_SCHEMA");
                let accepted = roundtrip(&last.compare_record(&a, &after).unwrap());
                assert!(accepted.result.is_ok());
                assert!(accepted.rejected_facts.is_empty());
                assert_eq!(
                    a.compare_record(&last, &accepted).unwrap().result,
                    direct.result
                );
            }
        }
    }
}

#[test]
fn wide_integers_survive_non_numeric_candidates_and_nested_arrays() {
    let make = |ty: &str| {
        compile(&"{n: {type: NUM, required: true}, obj: {type: OBJECT, required: true, fields: {xs: {type: ARRAY, items: NUM, required: true}}}}".replace("NUM",ty),PASS).unwrap()
    };
    let first = make("INTEGER");
    let middle = make("STRING");
    let last = make("NUMBER");
    for token in ["18446744073709551616", "-9223372036854775809"] {
        for (n, x) in [(token, "1"), ("1", token), (token, token)] {
            let wire = format!(r#"{{"n":{n},"obj":{{"xs":[{x}]}}}}"#);
            let raw = wire.as_bytes();
            let initial = first.rejected_input(raw, 0).unwrap();
            let direct = first.compare_record(&last, &initial).unwrap();
            assert_eq!(direct.result.as_ref().unwrap_err().code, "E_INPUT_SCHEMA");
            let mut recorded = middle.record(middle.parse_facts(raw).unwrap(), 0, &Unbound);
            middle.retain_record_numbers(&mut recorded, raw).unwrap();
            for mid in [
                recorded,
                middle.simulate_record(&initial).unwrap(),
                first.compare_record(&middle, &initial).unwrap(),
                first.compare_record_strict(&middle, &initial).unwrap(),
            ] {
                let mid = serde_json::from_slice(&serde_json::to_vec(&mid).unwrap()).unwrap();
                assert_eq!(middle.replay(&mid).unwrap(), mid);
                for after in [
                    last.simulate_record(&mid).unwrap(),
                    middle.compare_record(&last, &mid).unwrap(),
                    middle.compare_record_strict(&last, &mid).unwrap(),
                ] {
                    assert_eq!(after.result, direct.result, "{wire}");
                    assert_eq!(last.replay(&after).unwrap(), after);
                }
            }
        }
    }
}

#[test]
fn fixture_recording_is_independent_of_case_expectations() {
    let policy = compile("{n: {type: INTEGER, required: true}}", PASS).unwrap();
    for token in ["1.5", "1e-999", "1e400", r#""bad""#, "100"] {
        for assertion in [
            r#""expected":{"outcome":"APPROVE"}"#,
            r#""error":"E_INPUT_SCHEMA""#,
        ] {
            let wire=r#"{"as_of":1,"responses":{},"calls":[],"cases":[{"name":"x","facts":{"n":TOKEN},"calls":[],ASSERT}]}"#.replace("TOKEN",token).replace("ASSERT",assertion);
            let suite = codel::Fixtures::parse(wire.as_bytes()).unwrap();
            let raw = br#"{"n":100}"#;
            let val = policy.parse_facts(raw).unwrap();
            let r = suite.record(&policy, val.clone(), None, Some("x")).unwrap();
            assert_eq!(
                r,
                suite
                    .record_with_source(&policy, val, None, Some("x"), Some(raw))
                    .unwrap()
            );
            assert_eq!(r, suite.record_json(&policy, raw, None, Some("x")).unwrap());
            assert_eq!(
                r.result.as_ref().err().map(|e| e.code.as_str()),
                (token != "100").then_some("E_INPUT_SCHEMA")
            );
            assert_eq!(policy.replay(&r).unwrap(), r);
        }
    }
}

#[test]
fn disjunctions_cover_only_guaranteed_writes_across_ordered_exits() {
    let fields="{a: {type: BOOLEAN, required: true}, b: {type: BOOLEAN, required: true}, c: {type: BOOLEAN, required: true}}";
    let template = r#"pipeline:
  id: main
  step:
STEPS
  decision:
    - {when: 'READ', results: {outcome: APPROVE, set: {x: "${vars.x}"}}}
    - {default: true, results: {outcome: REVIEW}}
RESOURCES"#;
    let check = |steps: &str, resources: &str, conditional: bool| {
        let src = template
            .replace("STEPS", steps)
            .replace("RESOURCES", resources);
        for weak in ["facts.c", "facts.a || facts.c", "true"] {
            assert_eq!(
                compile(fields, &src.replace("READ", weak))
                    .unwrap_err()
                    .code,
                "E_INVALID_REF"
            );
        }
        for guard in ["facts.a || facts.b", "facts.b || facts.a"] {
            if conditional {
                assert!(compile(fields, &src.replace("READ", guard)).is_err());
            }
            for read in [
                format!("({guard}) && facts.c"),
                format!("facts.c && ({guard})"),
                guard.to_owned(),
            ] {
                if conditional && read == guard {
                    continue;
                }
                let policy = compile(fields, &src.replace("READ", &read)).unwrap();
                for bits in 0..8 {
                    let (a, b, c) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
                    let rec = policy.record(json!({"a":a,"b":b,"c":c}), 0, &Unbound);
                    assert_eq!(policy.replay(&rec).unwrap(), rec);
                    let hit = (a || b) && (c || read == guard);
                    assert_eq!(
                        rec.result.unwrap()["set"]["x"],
                        if hit { json!(42) } else { Value::Null }
                    );
                }
            }
        }
    };
    let steps = r#"    - id: choose
      route:
        - {when: facts.a, next: w1}
        - {when: facts.b, next: w2}
        - {default: true, next: end}
    - {id: w1, rule: write_x, next: NEXT}
    - {id: w2, rule: write_x, next: NEXT}"#;
    let resources = r#"rule:
  - {id: write_x, when: facts.c, set: {vars.x: 42}}
  - {id: log_it, when: "true", set: {vars.log: 1}}"#;
    for path in [
        steps.replace("NEXT", "end"),
        steps.replace("NEXT", "log") + "\n    - {id: log, rule: log_it, next: end}",
    ] {
        check(&path, resources, true);
        check(&path, &resources.replace("facts.c", "\"true\""), false);
    }
    check(
        "    - {id: w, ruleset: veto, next: end}",
        r#"ruleset: [{id: veto, mode: VETO, rules: [first, second]}]
rule:
  - {id: first, when: facts.a, set: {vars.x: 42}}
  - {id: second, when: facts.b, set: {vars.x: 42}}"#,
        false,
    );
    check(
        "    - {id: w, table: limits, next: end}",
        r#"table:
  id: limits
  inputs: [facts.a, facts.b]
  outputs: [signal, vars.x]
  rows: [['== true', '*', APPROVE, 42], ['*', '== true', REVIEW, 42]]
  default: {signal: REVIEW}"#,
        false,
    );
}
