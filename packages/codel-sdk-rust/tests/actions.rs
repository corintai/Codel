use codel::{err, Call, Policy, Result, Unbound};
use serde_json::json;

const INPUT:&str="name: calls\nfields: {n: {type: INTEGER, required: true}, label: {type: STRING, required: false}}";
const DECL: &str = "action: [{id: ticket, params: {n: INTEGER, label: STRING}}]";
const SOURCE: &str = r#"codel: "0.1"
import:
  actions: [outputs.yaml]
registry:
  - {when: "true", pipeline: route}
pipeline:
  id: route
  decision:
    - when: exists(facts.label)
      results:
        outcome: REVIEW
        actions:
          - action: ticket
            params: {n: "${facts.n}", label: "${facts.label}-${facts.n}"}
          - action: page
    - default: true
      results: {outcome: PASS}
"#;

fn policy(source: &str, decl: &str) -> Result<Policy> {
    Policy::compile(&["registry.yaml"], INPUT, |f| {
        Ok(if f == "outputs.yaml" { decl } else { source }.to_owned())
    })
}

#[test]
fn typed_intents_snapshot_and_replay() {
    let p = policy(SOURCE, DECL).unwrap();
    let tape = p.record(json!({"n":2,"label":"case"}), 7, &Unbound);
    assert!(tape.observations.is_empty());
    let response = json!({"outcome":"REVIEW","actions":[{"action":"ticket","params":{"n":2,"label":"case-2"}},{"action":"page"}]});
    assert_eq!(tape.result.as_ref().unwrap(), &response);
    let bound = DECL
        .replace("id: ticket", "id: ticket, provider: [cases, audit]")
        .replace("id: page", "id: page, provider: sms");
    assert!(policy(SOURCE, &bound).is_err());
    assert_eq!(p.replay(&tape).unwrap().result.unwrap(), response);
    assert_eq!(
        p.execute(json!({"n":1}), 7, &Unbound).unwrap(),
        json!({"outcome":"PASS"})
    );
}

#[test]
fn computed_action_parameters_require_explicit_integer_rounding() {
    let rounded = SOURCE.replace("${facts.n}", "${round(facts.n / 2)}");
    let p = policy(&rounded, DECL).unwrap();
    let tape = p.record(json!({"n": 5, "label": "case"}), 7, &Unbound);
    assert_eq!(
        tape.result.as_ref().unwrap()["actions"][0]["params"]["n"],
        3
    );
    assert_eq!(p.replay(&tape).unwrap(), tape);
    for expr in ["facts.n / 2", "sqrt(facts.n)", "min(facts.n, 5.0)"] {
        let invalid = rounded.replace("round(facts.n / 2)", expr);
        assert_eq!(policy(&invalid, DECL).unwrap_err().code, "E_TYPE");
    }
}

#[test]
fn declaration_reference_and_argument_errors() {
    for (old, new) in [
        ("- action: page", "- page"),
        ("- action: page", "- {action: page, provider: web}"),
        ("- action: page", "- {action: missing, params: {x: 1}}"),
        ("- action: page", "- action: ticket"),
        ("- action: page", "- {action: page, params: {unknown: 1}}"),
        ("n: \"${facts.n}\", ", ""),
        ("${facts.n}", "oops"),
        ("exists(facts.label)", "facts.n > 1"),
        ("${facts.n}", "${vars.undefined}"),
    ] {
        assert!(policy(&SOURCE.replace(old, new), DECL).is_err(), "{new}");
    }
    for bad in [
        "[]",
        "[a, a]",
        "42",
        "null",
        "' '",
        "[a, 1]",
        "{id: a}",
        "'${facts.label}'",
    ] {
        let decl = DECL.replace("id: ticket", &format!("id: ticket, provider: {bad}"));
        assert!(policy(SOURCE, &decl).is_err(), "{bad}");
    }
    for decl in [
        "action: []",
        "action: [{id: page}, {id: page}]",
        "action: [{id: ticket, params: {n: OBJECT}}]",
    ] {
        assert!(policy(SOURCE, decl).is_err());
    }
    let src = SOURCE.replace("import:\n  actions: [outputs.yaml]\n", "");
    let e = Policy::compile(&["registry.yaml", "outputs.yaml"], INPUT, |f| {
        Ok(if f == "outputs.yaml" {
            DECL.into()
        } else {
            src.clone()
        })
    })
    .unwrap_err();
    assert_eq!(e.code, "E_IMPORT_REQUIRED");
    let child=format!("{}\n---\npipeline:\n  id: parent\n  step: [{{id: call, pipeline: route, next: end}}]\n  decision: [{{default: true, results: {{outcome: PASS}}}}]",SOURCE.replace("pipeline: route","pipeline: parent"));
    assert_eq!(
        policy(&child, DECL).unwrap_err().code,
        "E_INVALID_STRUCTURE"
    );
}

#[test]
fn rounded_values_reach_integer_state_and_action_in_the_same_record() {
    let source = SOURCE
        .replace(
            "pipeline:\n",
            r#"state: [{id: counter, from: counter, key: facts.n, value_type: INTEGER}]
pipeline:
  step:
    - {id: count, state: counter, operation: INCREMENT, value: "${floor(facts.n / 2)}", next: end}
"#,
        )
        .replace("n: \"${facts.n}\"", "n: \"${ceil(facts.n / 2)}\"");
    let p = policy(&source, DECL).unwrap();
    let host = |c: &Call| match c.kind.as_str() {
        "state" => Ok(json!({"found": false})),
        "commit" => {
            assert_eq!(c.args[0]["value"], json!(2));
            Ok(json!({"committed": true}))
        }
        _ => panic!("unexpected call {c:?}"),
    };
    let tape = p.record(json!({"n": 5, "label": "case"}), 7, &host);
    assert_eq!(tape.observations.len(), 2);
    assert_eq!(
        tape.result.as_ref().unwrap()["actions"][0]["params"]["n"],
        3
    );
    assert_eq!(p.replay(&tape).unwrap(), tape);
    let invalid = source.replace("floor(facts.n / 2)", "facts.n / 2");
    assert_eq!(policy(&invalid, DECL).unwrap_err().code, "E_TYPE");
}

#[test]
fn dynamic_type_failure_cancels_staged_write() {
    let source = SOURCE
        .replace(
            "pipeline:\n",
            r#"feature: [{id: raw, from: raw, lookup: {where: id == 'sample'}}]
state: [{id: counter, from: counter, key: facts.n, value_type: INTEGER}]
pipeline:
  step: [{id: inc, state: counter, operation: INCREMENT, value: 1, next: end}]
"#,
        )
        .replace("n: \"${facts.n}\"", "n: \"${feature.raw}\"");
    let p = policy(&source, DECL).unwrap();
    let host = |c: &Call| match c.kind.as_str() {
        "state" => Ok(json!({"found":false})),
        "lookup" => Ok(json!({"found":true,"value":"oops"})),
        "commit" => panic!("must not commit invalid intent"),
        _ => Err(err("E_PROVIDER", "unexpected")),
    };
    let record = p.record(json!({"n":1,"label":"case"}), 0, &host);
    assert_eq!(record.result.unwrap_err().code, "E_TYPE");
    assert_eq!(record.observations.len(), 2);
}
