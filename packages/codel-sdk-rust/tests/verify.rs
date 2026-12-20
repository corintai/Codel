use codel::{Fixtures, Policy, Value};
use serde_json::json;

fn policy() -> Policy {
    let yaml = r#"codel: "0.1"
registry: [{when: "true", pipeline: review}]
pipeline:
  id: review
  decision:
    - default: true
      results: {outcome: APPROVE, set: {total: "${facts.amount}"}}
"#;
    Policy::compile(
        &["registry.yaml"],
        "name: demo\nfields: {amount: {type: INTEGER, required: true}}",
        |_| Ok(yaml.into()),
    )
    .unwrap()
}

fn suite(assertion: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"schema_version":1,"as_of":123,"facts":{"amount":5},
        "assertions":[assertion]}))
    .unwrap()
}

#[test]
fn malformed_assertion_cannot_hide_behind_a_valid_check() {
    let p = policy();
    for field in [
        "allow_state_writes",
        "when",
        "outcome",
        "calls",
        "set",
        "unchanged",
        "no_new_calls",
        "forbidden_outcomes",
        "forbidden_actions",
        "required_actions",
        "forbidden_calls",
    ] {
        let mut assertion = json!({"id":"test","outcome":"APPROVE","calls":[]});
        assertion[field] = Value::Null;
        let error = p.verify_domain(&[], &suite(assertion), None).unwrap_err();
        assert_eq!(error.code, "E_FIXTURE");
        assert!(
            error.message.contains(&format!("/assertions/0/{field}")),
            "{error}"
        );
    }
    for assertion in [
        json!([
            "test",
            false,
            false,
            "true",
            "APPROVE",
            [],
            [],
            [],
            [],
            [],
            false,
            {}
        ]),
        json!({"id":"test","outcome":"APPROVE","when":true}),
        json!({"id":"test","outcome":"APPROVE","allow_state_writes":"false"}),
        json!({"id":"test","forbidden_calls":[],"set":{},"allow_state_writes":true}),
    ] {
        let error = p.verify_domain(&[], &suite(assertion), None).unwrap_err();
        assert_eq!(error.code, "E_FIXTURE");
    }
}

#[test]
fn null_inside_set_is_checked_as_a_value() {
    let p = policy();
    for (expected, passed) in [
        (json!({"total":5}), true),
        (json!({"total":null}), false),
        (json!({"missing":null}), false),
    ] {
        let bytes = suite(json!({"id":"check","set":expected}));
        let report = p.verify_domain(&[], &bytes, None).unwrap();
        assert_eq!(report["passed"], passed, "{report}");
        if !passed {
            assert_eq!(report["reports"][0]["counterexamples"][0]["field"], "set");
        }
    }
}

#[test]
fn fixture_case_options_cannot_be_disabled_with_null() {
    let parse = |case: Value| {
        let bytes = serde_json::to_vec(&json!({"as_of":1,"calls":[],"responses":{},
            "cases":[case]}))
        .unwrap();
        Fixtures::parse(&bytes)
    };
    let mut case = json!({"name":"x","calls":[],"expected":{"outcome":"PASS","set":{"v":null}},
        "facts":{"optional":null},"responses":{"lookup.item":{"found":true,"value":null}}});
    parse(case.clone()).unwrap();
    for key in ["error", "as_of", "expected"] {
        if key == "expected" {
            case["error"] = json!("E_PROVIDER");
        }
        let mut row = case.clone();
        row[key] = Value::Null;
        let err = parse(row).err().unwrap();
        assert_eq!(err.code, "E_FIXTURE");
        assert!(err.message.contains(&format!("/cases/0/{key}")));
    }
}
