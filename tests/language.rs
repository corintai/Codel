//! Reproducible generated cases against the public compiler and both execution paths.
use crate::support::*;
use codel::{Policy, Unbound};
use serde_json::json;

const SCHEMA: &str = "name: sample\nfields: {n: {type: INTEGER, required: true}}";
fn source(when: &str) -> String {
    // Keep YAML quoting diagnostics independent of the expression under test.
    source_yaml(&json!(when).to_string())
}

fn source_yaml(when: &str) -> String {
    format!(
        r#"codel: "0.1"
registry: [{{pipeline: sample, when: 'true'}}]
---
pipeline:
  id: sample
  name: Sample
  decision:
    - when: {when}
      results: {{outcome: APPROVE}}
    - default: true
      results: {{outcome: DECLINE}}
"#
    )
}
fn compile(text: &str) -> codel::Result<Policy> {
    Policy::compile(&["registry.yaml"], SCHEMA, |_| Ok(text.to_owned()))
}

#[test]
fn generated_expressions_match_reference_and_replay() {
    for op in ["+", "-", "*", "%"] {
        let p = compile(&source(&format!("facts.n {op} 3 >= 1"))).unwrap();
        for n in -75..=75 {
            let v = match op {
                "+" => n + 3,
                "-" => n - 3,
                "*" => n * 3,
                _ => n % 3,
            };
            let facts = json!({"n":n});
            let fast = p.execute(facts.clone(), AS_OF, &Unbound);
            let r = run(&p, facts, &Unbound);
            assert_eq!(fast, r.result);
            assert_eq!(
                fast.unwrap()["outcome"],
                if v >= 1 { "APPROVE" } else { "DECLINE" }
            );
        }
    }
}

#[test]
fn short_circuit_and_integer_limits() {
    let p = compile(&source("facts.n == 0 || 1 / facts.n > 0")).unwrap();
    assert_eq!(
        p.execute(json!({"n":0}), 0, &Unbound).unwrap()["outcome"],
        "APPROVE"
    );
    let p = compile(&source("facts.n + 1 > 0")).unwrap();
    assert!(p
        .execute(json!({"n":9007199254740990_i64}), 0, &Unbound)
        .is_ok());
    assert!(p
        .execute(json!({"n":9007199254740991_i64}), 0, &Unbound)
        .is_err());
    for value in [json!(null), json!(""), json!(9007199254740992_i64)] {
        assert_eq!(
            p.execute(json!({"n":value}), 0, &Unbound).unwrap_err().code,
            "E_INPUT_SCHEMA"
        );
    }
}

#[test]
fn mutated_documents_never_panic_or_change_between_runs() {
    let valid = source("facts.n >= 10");
    compile(&valid).unwrap();
    let mut seed = 0x5eed_u32;
    for _ in 0..512 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let i = seed as usize % valid.len();
        let mut mutated = valid.clone();
        mutated.replace_range(
            i..i + 1,
            ["", ":", "{", "$", "'", "\n", "☃", "\0"][seed as usize >> 28 & 7],
        );
        if let Ok(policy) = compile(&mutated) {
            let facts = json!({"n":11});
            assert_eq!(
                policy.execute(facts.clone(), AS_OF, &Unbound),
                run(&policy, facts, &Unbound).result
            );
        }
    }
}

#[test]
fn public_arithmetic_preserves_signed_remainders_and_binary64_division() {
    let doc = source("true").replace(
        "outcome: APPROVE",
        "outcome: APPROVE, set: {rem: \"${facts.n % 3}\", quotient: \"${8 / facts.n}\"}",
    );
    let p = compile(&doc).unwrap();
    let negative = run(&p, json!({"n":-7}), &Unbound).result.unwrap();
    assert_eq!(negative["set"]["rem"], -1);
    let positive = p.execute(json!({"n":2}), AS_OF, &Unbound).unwrap();
    assert_eq!(positive["set"]["quotient"], json!(4.0));
    assert!(positive["set"]["quotient"].is_f64());
    assert_eq!(
        p.execute(json!({"n":0}), AS_OF, &Unbound).unwrap_err().code,
        "E_DIVISION_BY_ZERO"
    );
}

#[test]
fn contains_matches_membership_and_replays_for_typed_arrays_and_strings() {
    let schema = r#"name: membership
fields:
  roles: {type: ARRAY, items: STRING, required: false}
  amounts: {type: ARRAY, items: NUMBER, required: true}
  flags: {type: ARRAY, items: BOOLEAN, required: true}
  name: {type: STRING, required: true}
  n: {type: INTEGER, required: true}
"#;
    let build = |when: &str| Policy::compile(&["registry.yaml"], schema, |_| Ok(source(when)));
    let input =
        json!({"roles":["admin","admin"],"amounts":[1.0,2.5],"flags":[true],"name":"管理员","n":1});
    for (test, expected) in [
        (
            r#"exists(facts.roles) && facts.roles contains "admin""#,
            true,
        ),
        (r#"exists(facts.roles) && "admin" in facts.roles"#, true),
        (
            r#"exists(facts.roles) && facts.roles not contains "adm""#,
            true,
        ),
        (
            r#"exists(facts.roles) && "admin" not in facts.roles"#,
            false,
        ),
        (
            r#"exists(facts.roles) && "admin" not_in facts.roles"#,
            false,
        ),
        ("facts.amounts contains facts.n", true),
        ("facts.amounts not contains 1", false),
        ("facts.flags contains true", true),
        ("facts.flags not contains false", true),
        (r#"facts.name contains "管理""#, true),
        (r#"facts.name not contains "员""#, false),
        (r#"facts.name not contains """#, false),
        ("[1, 2.5] contains facts.n", true),
        ("[] not contains facts.n", true),
    ] {
        let p = build(test).unwrap_or_else(|e| panic!("{test}: {e}"));
        let fast = p.execute(input.clone(), AS_OF, &Unbound).unwrap();
        let traced = run(&p, input.clone(), &Unbound);
        assert_eq!(fast, traced.result.unwrap(), "{test}");
        assert_eq!(
            fast["outcome"],
            if expected { "APPROVE" } else { "DECLINE" },
            "{test}"
        );
    }
    let p = build(r#"exists(facts.roles) && facts.roles not contains "admin""#).unwrap();
    let mut request = input.clone();
    request["roles"] = json!([]);
    assert_eq!(
        p.execute(request.clone(), AS_OF, &Unbound).unwrap()["outcome"],
        "APPROVE"
    );
    request.as_object_mut().unwrap().remove("roles");
    assert_eq!(
        p.execute(request.clone(), AS_OF, &Unbound).unwrap()["outcome"],
        "DECLINE"
    );
    request["roles"] = json!([1]);
    assert_eq!(
        p.execute(request, AS_OF, &Unbound).unwrap_err().code,
        "E_INPUT_SCHEMA"
    );
    for bad in [
        r#"facts.roles contains "admin""#,
        "facts.flags contains 1",
        r#"facts.amounts not contains "2""#,
        "facts.amounts contains null",
        "facts.amounts contains facts.flags",
        "facts.name not contains 1",
        "facts.n contains 1",
        "facts.flags contains [true]",
        r#"[1, "1"] contains facts.n"#,
    ] {
        assert!(build(bad).is_err(), "{bad}");
    }
}

#[test]
fn double_negation_suggestions_preserve_decisions_and_short_circuiting() {
    for (guard, expected) in [
        ("{not: ['facts.n != 3']}", "facts.n == 3"),
        ("{not: [{all: ['facts.n != 3']}]}", "facts.n == 3"),
        ("{not: ['!exists(facts.n)']}", "exists(facts.n)"),
        ("{not: [{not: ['facts.n < 1']}]}", "facts.n < 1"),
        ("'!!(facts.n > 0)'", "facts.n > 0"),
        ("'!(facts.n not in [1, 2])'", "facts.n in [1,2]"),
        ("'!(facts.n not_in [1, 2])'", "facts.n in [1,2]"),
        ("'!([1, 2] not contains facts.n)'", "[1,2] contains facts.n"),
        ("'exists(facts.n) != false'", "exists(facts.n)"),
        ("'!(exists(facts.n) == false)'", "exists(facts.n)"),
        ("'!exists(facts.n) == false'", "exists(facts.n)"),
        ("'false == !exists(facts.n)'", "exists(facts.n)"),
    ] {
        let original = compile(&source_yaml(guard)).unwrap();
        let warnings = original.warnings();
        assert_eq!(warnings.len(), 1, "{guard}");
        assert_eq!(warnings[0]["field"], "/pipeline/sample/decision/0/when");
        assert_eq!(warnings[0]["suggestion"], expected, "{guard}");
        let edited = compile(&source(expected)).unwrap();
        assert!(edited.warnings().is_empty());
        for n in [-1, 0, 1, 2, 3] {
            let facts = json!({"n": n});
            assert_eq!(
                original.execute(facts.clone(), AS_OF, &Unbound).unwrap(),
                edited.execute(facts, AS_OF, &Unbound).unwrap(),
                "{guard}, n={n}"
            );
        }
    }
}

#[test]
fn formatting_preserves_nullable_comparisons() {
    for comparison in ["feature.verified != false", "false != feature.verified"] {
        let guard = format!("facts.active && {comparison}");
        assert_eq!(
            codel::structured_condition(&guard),
            Some(json!({"all":["facts.active",comparison]}))
        );
    }
    assert_eq!(
        codel::structured_condition("!(feature.verified == false)"),
        Some(json!({"not":["feature.verified == false"]}))
    );
}

#[test]
fn named_negation_literals_and_binary_operators_have_no_suggestion() {
    for guard in [
        "facts.n != 0",
        "facts.n not in [1, 2]",
        "[1, 2] not contains facts.n",
        r#""!!" != "not in""#,
        "null != false",
    ] {
        assert!(
            compile(&source(guard)).unwrap().warnings().is_empty(),
            "{guard}"
        );
    }
    let grouped = source_yaml("{not: ['facts.n < 1']}");
    assert!(compile(&grouped).unwrap().warnings().is_empty());
}

#[test]
fn legacy_not_warns_with_a_condition_tree_and_preserves_quoted_data() {
    for (legacy, replacement) in [
        ("!exists(facts.n)", json!({"not":["exists(facts.n)"]})),
        (
            "!(facts.n != 1 && facts.n != 2)",
            json!({"not":[{"all":["facts.n != 1","facts.n != 2"]}]}),
        ),
        (
            "!exists(facts.n) || facts.n != 0 && !(facts.n < 2)",
            json!({"any":[{"not":["exists(facts.n)"]},{"all":["facts.n != 0",{"not":["facts.n < 2"]}]}]}),
        ),
        (
            r#"!(",!" contains "!")"#,
            json!({"not":[r#"",!" contains "!""#]}),
        ),
    ] {
        let p = compile(&source(legacy)).unwrap();
        let w = p.warnings();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0]["code"], "prefer_not");
        assert_eq!(w[0]["suggestion"], replacement, "{legacy}");
        let updated = compile(&source_yaml(&replacement.to_string())).unwrap();
        assert!(updated.warnings().is_empty());
        for n in [0, 1, 2, 3] {
            let facts = json!({"n": n});
            assert_eq!(
                p.execute(facts.clone(), AS_OF, &Unbound),
                updated.execute(facts, AS_OF, &Unbound)
            );
        }
    }
    // A condition group cannot replace a scalar operand of equality.
    let p = compile(&source("!exists(facts.n) == exists(facts.n)")).unwrap();
    assert_eq!(p.warnings()[0]["code"], "prefer_not");
    assert!(p.warnings()[0].get("suggestion").is_none());
}

#[test]
fn legacy_boolean_operators_suggest_one_ordered_condition_tree() {
    for (expr, code, expected) in [
        (
            "facts.n > 0 && facts.n < 3 && facts.n != 2",
            "prefer_all",
            json!({"all":["facts.n > 0","facts.n < 3","facts.n != 2"]}),
        ),
        (
            "facts.n == 0 || facts.n > 1 && facts.n < 3",
            "prefer_any",
            json!({"any":["facts.n == 0",{"all":["facts.n > 1","facts.n < 3"]}]}),
        ),
        (
            "(facts.n == 0 || facts.n > 1) && facts.n < 3",
            "prefer_all",
            json!({"all":[{"any":["facts.n == 0","facts.n > 1"]},"facts.n < 3"]}),
        ),
        (
            "!(facts.n == 0 || facts.n == 2) && 10 / facts.n > 1",
            "prefer_not",
            json!({"all":[{"not":[{"any":["facts.n == 0","facts.n == 2"]}]},"(10 / facts.n) > 1"]}),
        ),
        (
            "!(facts.n != 0) || !!(10 / facts.n > 1)",
            "double_negation",
            json!({"any":["facts.n == 0","(10 / facts.n) > 1"]}),
        ),
    ] {
        let original = compile(&source(expr)).unwrap();
        let [w] = original.warnings() else {
            panic!("expected one warning for {expr}")
        };
        assert_eq!(w["code"], code);
        assert_eq!(w["source"], "registry.yaml");
        assert_eq!(w["field"], "/pipeline/sample/decision/0/when");
        assert_eq!(w["suggestion"], expected);
        let edited = compile(&source_yaml(&expected.to_string())).unwrap();
        assert!(edited.warnings().is_empty());
        for n in [-1, 0, 1, 2, 3] {
            let facts = json!({"n":n});
            assert_eq!(
                original.execute(facts.clone(), AS_OF, &Unbound).unwrap(),
                edited.execute(facts, AS_OF, &Unbound).unwrap(),
                "{expr}, n={n}"
            );
        }
    }
    let literal = compile(&source(r#""&&" != "||""#)).unwrap();
    assert!(literal.warnings().is_empty());
    let operand = compile(&source("(facts.n == 1 || facts.n == 2) == true")).unwrap();
    assert_eq!(operand.warnings()[0]["code"], "prefer_any");
    assert!(operand.warnings()[0].get("suggestion").is_none());
}

// An independent i128 oracle covers both sides of the exact integer limit.
// Keep generation deterministic so the same failure can be replayed in CI.
#[test]
fn integer_arithmetic_matches_wide_oracle_and_replay() {
    const LIMIT: i64 = (1 << 53) - 1;
    let bounds = [-LIMIT, -LIMIT + 1, -3, -1, 0, 1, 2, LIMIT - 1, LIMIT];
    let schema = "name: sample\nfields:\n  n: {type: INTEGER, required: true}\n  m: {type: INTEGER, required: true}";
    for op in ['+', '-', '*', '%'] {
        let text = source("true").replace(
            "outcome: APPROVE",
            &format!(r#"outcome: APPROVE, set: {{v: "${{facts.n {op} facts.m}}"}}"#),
        );
        let policy = Policy::compile(&["registry.yaml"], schema, |_| Ok(text.clone())).unwrap();
        for n in bounds {
            for m in bounds {
                let facts = json!({"n":n,"m":m});
                let result = run(&policy, facts.clone(), &Unbound).result;
                assert_eq!(policy.execute(facts, AS_OF, &Unbound), result);
                let (a, b) = (i128::from(n), i128::from(m));
                let expected = match op {
                    '+' => Some(a + b),
                    '-' => Some(a - b),
                    '*' => Some(a * b),
                    '%' => a.checked_rem(b),
                    _ => unreachable!(),
                };
                match expected {
                    None => assert_eq!(result.unwrap_err().code, "E_DIVISION_BY_ZERO"),
                    Some(v) if v.abs() > i128::from(LIMIT) => {
                        assert_eq!(result.unwrap_err().code, "E_NUMBER_OVERFLOW");
                    }
                    Some(v) => {
                        assert_eq!(result.unwrap()["set"]["v"], json!(v as i64), "{n} {op} {m}")
                    }
                }
            }
        }
    }
}

#[test]
fn fuzz_expression_and_json_inputs_are_deterministic() {
    let mut seed = std::env::var("CODEL_FUZZ_SEED").map_or(12345_u32, |s| s.parse().unwrap());
    let cases = std::env::var("CODEL_FUZZ_CASES").map_or(256_usize, |s| s.parse().unwrap());
    assert!(cases > 0);
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as usize
    };
    let tokens = [
        "(",
        ")",
        " && ",
        " || ",
        "?",
        "!",
        "null",
        "facts.n",
        " - ",
        " + ",
        "0",
        " / ",
        "1",
        ">",
        "1e+",
        "雪",
        "\0",
        " ",
        "\n",
        "'x'",
        "9007199254740992",
        "[",
        "]",
    ];
    for i in 0..cases {
        let mut expr = String::from("facts.n > 0");
        for _ in 0..(1 + next() % 8) {
            let pos = next() % (expr.chars().count() + 1);
            let index = expr.char_indices().nth(pos).map_or(expr.len(), |v| v.0);
            expr.insert_str(index, tokens[next() % tokens.len()]);
        }
        let document = source(&expr);
        match (compile(&document), compile(&document)) {
            (Err(a), Err(b)) => assert_eq!(a, b, "case {i}: {expr:?}"),
            (Ok(a), Ok(b)) => {
                let facts = json!({"n":(next() % 17) as i64 - 8});
                assert_eq!(
                    a.execute(facts.clone(), AS_OF, &Unbound),
                    run(&b, facts, &Unbound).result,
                    "case {i}: {expr:?}"
                );
            }
            _ => panic!("inconsistent compilation, case {i}: {expr:?}"),
        }

        let mut bytes = serde_json::to_vec(&json!({"n":i,"expr":expr})).unwrap();
        let at = next() % bytes.len();
        bytes[at] = (next() >> 16) as u8;
        // The strict reader also rejects duplicate object keys. Every accepted
        // value must round-trip even if the mutated text is not canonical.
        if let Ok(value) = codel::strict_json::<serde_json::Value>(&bytes) {
            let wire = serde_json::to_vec(&value).unwrap();
            assert_eq!(
                codel::strict_json::<serde_json::Value>(&wire).unwrap(),
                value
            );
        }
    }
}
