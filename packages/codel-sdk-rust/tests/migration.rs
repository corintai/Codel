use codel::{Call, Metrics, Policy, Result, Value};
use serde_json::json;

const POLICY: &str = r#"codel: "0.1"
import:
  models: [first.yaml]
registry: [{when: "true", pipeline: p}]
pipeline:
  id: p
  name: Score
  steps:
    - {id: check, rule: large, next: end}
  decision:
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
model:
  id: final_score
  provider: service2
  revision: v2
  params: {risk: model.first.risk, amount: facts.amount}
  fields: {risk: NUMBER}
"#;
const FIRST: &str = r#"features:
  - name: count
    tags: [risk]
    datasource: db
    type: LOOKUP
    lookup: {method: GET, query_key: sample}
model:
  id: first
  provider: service1
  revision: v1
  params: {count: feature.count}
  fields: {risk: NUMBER}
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
    let bad = p.record(json!({"amount":3}), 100, &|_: &Call| {
        Ok(json!({"found":true,"value":null}))
    });
    assert!(bad.result.is_err());
    assert_eq!(bad.observations.len(), 1);
}
#[test]
fn malformed_chain() {
    assert_eq!(
        policy(&FIRST.replace("feature.count", "model.first.risk"))
            .err()
            .unwrap()
            .code,
        "E_INVALID_GRAPH"
    );
    assert!(policy(&FIRST.replace("feature.count", "model.first.absent")).is_err());
    assert!(policy(&FIRST.replace("feature.count", "feature.unknown")).is_err());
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
    assert_eq!(
        p.model_plan("final_score").unwrap(),
        ["first", "final_score"]
    );
    let other = policy(&FIRST.replace("v1", "v2")).unwrap();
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
