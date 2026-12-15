//! Reproducible generated cases against the public compiler and both execution paths.
use crate::support::*;
use codel::{Policy, Unbound};
use serde_json::json;

const SCHEMA: &str = "name: sample\nfields: {n: {type: INTEGER, required: true}}";
fn source(when: &str) -> String {
    format!(
        r#"codel: "0.1"
registry: [{{pipeline: sample, when: 'true'}}]
---
pipeline:
  id: sample
  name: Sample
  decision:
    - when: '{when}'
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
