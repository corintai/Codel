use codel::{Call, Metrics, Policy, Result, Value};
use serde_json::json;

const POLICY: &str = r#"codel: "0.1"
import:
  features: [first.yaml]
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Score
  step:
    - id: first
      model: first
      params: {count: "${feature.count}"}
      next: final_score
    - id: final_score
      model: final_score
      when: results.first.status == "COMPLETED"
      params: {risk: "${model.first.risk}", amount: "${facts.amount}"}
      next: check
    - id: check
      rule: large
      when:
        all:
          - results.first.status == "COMPLETED"
          - results.final_score.status == "COMPLETED"
      next: end
  decision:
    - when: results.check.status == "SKIPPED"
      results: {outcome: REVIEW}
    - when: results.check.matched
      results: {outcome: REVIEW}
    - default: true
      results: {outcome: PASS}
rule:
  id: large
  name: Large
  when:
    all:
      - model.final_score.risk > 3
      - model.first.risk > 0
"#;
const FIRST: &str = r#"feature:
  - id: count
    from: count
    tags: [risk]
    lookup: {where: id == 'sample'}
"#;
fn policy(first: &str) -> Result<Policy> {
    Policy::compile(
        &["registry.yaml"],
        "name: demo
fields: {amount: {type: INTEGER, required: true}}",
        |path| Ok(if path == "first.yaml" { first } else { POLICY }.into()),
    )
}
fn provider(c: &Call) -> Result<Value> {
    Ok(match c.id.as_str() {
        "count" => json!({"found":true,"value":2}),
        "first" => {
            assert_eq!(c.args, json!({"count":2}));
            json!({"risk":2})
        }
        "final_score" => {
            assert_eq!(c.args, json!({"risk":2,"amount":3}));
            json!({"risk":5})
        }
        _ => panic!("unexpected provider"),
    })
}
#[test]
fn chain() {
    let p = policy(FIRST).unwrap();
    assert_eq!(p.requirements().len(), 3);
    let metrics = Metrics::default();
    let (r, log) = p.profile(json!({"amount":3}), 100, &provider, &metrics);
    assert_eq!(r.result.as_ref().unwrap()["outcome"], "REVIEW");
    assert_eq!(
        r.observations
            .iter()
            .map(|o| o.call.id.as_str())
            .collect::<Vec<_>>(),
        ["count", "first", "final_score"]
    );
    assert_eq!(p.replay(&r).unwrap(), r);
    assert_eq!(metrics.snapshot()["counts"]["calls"], 3);
    for k in ["step", "rule", "condition", "decision"] {
        assert!(log.iter().any(|v| v["kind"] == k))
    }
    let (profiled, events, details) =
        p.profile_detailed(json!({"amount":3}), 100, &provider, &Metrics::default());
    assert_eq!(profiled, r);
    assert!(!details.truncated);
    assert_eq!(details.pipeline["decision"]["outcome"], "REVIEW");
    let index = details.pipeline["steps"][0]["events"][0].as_u64().unwrap() as usize;
    assert_eq!(r.trace[index]["event"], "step");
    assert_eq!(r.trace[index]["data"], details.pipeline["steps"][0]["id"]);
    assert_eq!(events.len(), log.len());
    let body = p
        .decision_response(codel::Execution::new().unwrap(), &profiled, details)
        .unwrap();
    assert_eq!(body["trace"]["features"]["count"]["value"], 2);
    assert_eq!(body["trace"]["models"][0]["id"], "first");
    assert_eq!(body["trace"]["summary"]["rules"]["matched"], 1);
    let (plain, details) = p.record_detailed(json!({"amount":3}), 100, &provider);
    let other = p
        .decision_response(codel::Execution::new().unwrap(), &plain, details)
        .unwrap();
    assert_ne!(body["execution_id"], other["execution_id"]);
    let stable = |mut body: Value| {
        body.as_object_mut().unwrap().remove("execution_id");
        for model in body["trace"]["models"].as_array_mut().unwrap() {
            assert!(model
                .as_object_mut()
                .unwrap()
                .remove("duration_us")
                .unwrap()
                .is_u64());
        }
        body
    };
    assert_eq!(stable(other), stable(body));
    let bad = p.record(json!({"amount":3}), 100, &|_: &Call| {
        Ok(json!({"found":true,"value":null}))
    });
    assert!(bad.result.is_err());
    assert_eq!(bad.observations.len(), 1);
}
#[test]
fn malformed_chain() {
    for path in ["model.first.risk", "model.unknown.risk", "feature.unknown"] {
        let source = POLICY.replace("feature.count", path);
        assert!(Policy::compile(
            &["registry.yaml"],
            "name: demo\nfields: {amount: {type: INTEGER, required: true}}",
            |path| Ok(if path == "first.yaml" { FIRST } else { &source }.into())
        )
        .is_err());
    }
}
#[test]
fn catalog_and_skip_reason() {
    let p = policy(FIRST).unwrap();
    assert_eq!(
        p.feature_values(&["count"], json!({"amount":3}), 100, &provider)
            .unwrap(),
        json!({"count":2})
    );
    assert_eq!(p.feature_plan(&["count", "count"]).unwrap(), ["count"]);
    assert!(p.feature_catalog(Some("risk")).get("count").is_some());
    assert_eq!(p.feature_catalog(Some("other")), json!({}));
    let other = policy(&FIRST.replace("from: count", "from: second")).unwrap();
    assert_eq!(p.compatibility(&other)["requires_review"], true);
    let (r, events) = p.profile(
        json!({"amount":3}),
        123,
        &|c: &Call| {
            if c.id == "final_score" {
                Ok(json!({"risk":0}))
            } else {
                provider(c)
            }
        },
        &Metrics::default(),
    );
    assert!(r.result.is_ok());
    assert!(events.iter().any(|v| v["reason"] == "short_circuit"));
}
